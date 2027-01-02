use std::path::PathBuf;
use std::time::Instant;

use crate::fs::{FileEntry, FileKind, FileTag, QuickPreviewData, format_drive_space, format_size};
use crate::gfx::{FontKey, Rect, Renderer, TextAlign};
use crate::git::{
    DiffLine, DiffLineKind, GitFileState, GitRefBadge, GitRefKind, SplitDiffRow,
};
use crate::layout::ShellLayout;
use crate::platform::CursorKind;
use crate::theme::{self, Color, Palette};

use super::state::*;
use super::VelumApp;

pub fn render_app(app: &mut VelumApp, gfx: &mut Renderer, layout: &ShellLayout) {
    app.hits.clear();
    app.diff_line_hits.clear();
    app.ctx_menu_parent_rect = Default::default();
    app.ctx_menu_sub_rect = Default::default();
    app.refresh_clipboard_cache();
    if app.transfer_active.is_none() {
        app.transfer_hud_rect = Default::default();
    }
    let pal = app.palette;

    gfx.begin_draw(theme::TRANSPARENT);

    gfx.set_cleartype(false);
    draw_sidebar(app, gfx, layout.sidebar, &pal);

    draw_tab_bar(app, gfx, layout.tab_bar, layout.tab_strip, layout.win_controls, &pal);

    gfx.set_cleartype(true);

    draw_toolbar(app, gfx, layout, &pal);

    draw_subtoolbar(app, gfx, layout.subtoolbar, &pal);

    gfx.fill_rect(layout.workspace, pal.bg_main);
    let show_search_chips = app.active_pane().is_search_mode
        || app.focus == FocusField::SearchInput
        || !app.search_input.text.trim().is_empty();
    let chips_h = if show_search_chips && layout.workspace.h > 96.0 { 28.0 } else { 0.0 };
    if chips_h > 0.0 {
        let chips_r = Rect::new(layout.workspace.x, layout.workspace.y, layout.workspace.w, chips_h);
        draw_search_chips_bar(app, gfx, chips_r, &pal);
    }
    let trim_top = |r: Rect| -> Rect {
        Rect::new(r.x, r.y + chips_h, r.w, (r.h - chips_h).max(40.0))
    };
    if app.batch_rename.is_none() {
        if !app.batch_previews.is_empty() {
            app.batch_previews.clear();
        }
        app.batch_rename_dirty = false;
    } else if app.batch_rename_dirty {
        app.batch_previews.clear();
        if let Some(ref br) = app.batch_rename {
            let mut counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::with_capacity(br.targets.len());
            let mut computed: Vec<(PathBuf, BatchPreview)> = Vec::with_capacity(br.targets.len());
            for (i, t) in br.targets.iter().enumerate() {
                let p = compute_batch_preview(t, i, br);
                *counts.entry(p.full_name.to_ascii_lowercase()).or_insert(0) += 1;
                computed.push((t.path.clone(), p));
            }
            for (path, mut p) in computed {
                let key = p.full_name.to_ascii_lowercase();
                let dup = counts.get(&key).copied().unwrap_or(0) > 1;
                p.has_conflict = dup || p.full_name.trim().is_empty();
                app.batch_previews.insert(path, p);
            }
        }
        app.batch_rename_dirty = false;
    }
    draw_pane(app, gfx, trim_top(layout.pane_primary), 0, &pal);
    if let Some(div_rect) = layout.split_divider {
        draw_split_divider(app, gfx, trim_top(div_rect), app.split_vertical, &pal);
    }
    if let Some(sec_rect) = layout.pane_secondary {
        draw_pane(app, gfx, trim_top(sec_rect), 1, &pal);
    }
    if let Some(prev_rect) = layout.preview_pane {
        draw_preview_pane(app, gfx, trim_top(prev_rect), &pal);
    }
    if app.settings.show_status_bar {
        draw_status_bar(app, gfx, layout.status_bar, &pal);
    }

    draw_drag_overlays(app, gfx, layout, &pal);
    draw_transfer_hud(app, gfx, layout.workspace, layout.window, &pal);
    draw_active_menu(app, gfx, layout.window, &pal);
    draw_active_modal(app, gfx, layout.window, &pal);
    draw_toasts(app, gfx, layout.workspace, layout.window, &pal);

    gfx.stroke_rect(layout.window, pal.border_window, 1.0);
    gfx.end_draw();
    app.flush_pending_viewport_requests();
}

fn push_hit_vec(
    hits: &mut Vec<HitRegion>,
    rect: Rect,
    action: HitAction,
    cursor: CursorKind,
    tooltip: Option<&'static str>,
) {
    hits.push(HitRegion {
        rect,
        action,
        cursor,
        tooltip,
    });
}

fn push_hit(
    app: &mut VelumApp,
    rect: Rect,
    action: HitAction,
    cursor: CursorKind,
    tooltip: Option<&'static str>,
) {
    push_hit_vec(&mut app.hits, rect, action, cursor, tooltip);
}

#[inline]
fn contrast_fg(bg: Color) -> Color {
    let luma = bg.r * 0.299 + bg.g * 0.587 + bg.b * 0.114;
    if luma > 0.65 {
        Color::rgb(16, 18, 22)
    } else {
        Color::rgb(255, 255, 255)
    }
}

#[inline]
fn rect_pressed(app: &VelumApp, rect: Rect) -> bool {
    app.mouse_down
        && app.mouse_down_pos.is_some_and(|(dx, dy)| rect.contains(dx, dy))
        && rect.contains(app.mouse_x, app.mouse_y)
}

#[inline]
fn ui_hovered(app: &VelumApp, rect: Rect) -> bool {
    app.active_menu.is_none()
        && app.active_modal.is_none()
        && !(app.transfer_active.is_some() && app.transfer_hud_rect.contains(app.mouse_x, app.mouse_y))
        && rect.contains(app.mouse_x, app.mouse_y)
}

#[inline]
fn hud_hovered(app: &VelumApp, rect: Rect) -> bool {
    app.active_menu.is_none()
        && app.active_modal.is_none()
        && rect.contains(app.mouse_x, app.mouse_y)
}

#[inline]
fn hud_pressed(app: &VelumApp, rect: Rect) -> bool {
    app.active_menu.is_none() && app.active_modal.is_none() && rect_pressed(app, rect)
}

#[inline]
fn entry_cut_alpha(app: &VelumApp, path: &std::path::Path) -> f32 {
    if app.is_path_cut(path) { 0.48 } else { 1.0 }
}

#[inline]
fn dim_entry_color(col: Color, alpha: f32) -> Color {
    if alpha < 0.99 { col.with_alpha(col.a * alpha) } else { col }
}

#[inline]
fn ui_pressed(app: &VelumApp, rect: Rect) -> bool {
    app.active_menu.is_none() && app.active_modal.is_none() && rect_pressed(app, rect)
}

#[inline]
fn active_drag_info(app: &VelumApp) -> Option<(&[PathBuf], f32, f32)> {
    if let Some(ref fd) = app.file_drag {
        if fd.active {
            return Some((&fd.paths, fd.cur_x, fd.cur_y));
        }
    }
    if let Some(ref ed) = app.external_drag {
        return Some((&ed.paths, ed.x, ed.y));
    }
    None
}

#[inline]
fn is_drag_drop_dir(app: &VelumApp, r: Rect, target_dir: &std::path::Path) -> bool {
    let Some((paths, mx, my)) = active_drag_info(app) else {
        return false;
    };
    r.contains(mx, my)
        && app.cached_is_dir(target_dir)
        && !crate::app::is_drag_target_forbidden(paths, target_dir)
}

#[inline]
fn is_drag_drop_target(app: &VelumApp, r: Rect, path: &std::path::Path, is_dir: bool) -> bool {
    let Some((paths, mx, my)) = active_drag_info(app) else {
        return false;
    };
    if !r.contains(mx, my) {
        return false;
    }
    if is_dir {
        return app.cached_is_dir(path) && !crate::app::is_drag_target_forbidden(paths, path);
    }
    let eq = paths.iter().any(|s| {
        s.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(path.to_string_lossy().trim_end_matches(['\\', '/']))
    });
    if eq {
        return false;
    }
    if path.extension().and_then(|s| s.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
        if let Some(t) = app.cached_lnk_target(path) {
            if t.is_dir() {
                return !crate::app::is_drag_target_forbidden(paths, &t);
            }
        }
    }
    app.open_with_app_for_entry(path, false).is_some()
}

#[inline]
fn menu_hovered(app: &VelumApp, rect: Rect) -> bool {
    app.active_modal.is_none() && rect.contains(app.mouse_x, app.mouse_y)
}

#[inline]
fn menu_pressed(app: &VelumApp, rect: Rect) -> bool {
    app.active_modal.is_none() && rect_pressed(app, rect)
}

#[inline]
fn modal_hovered(app: &VelumApp, rect: Rect) -> bool {
    rect.contains(app.mouse_x, app.mouse_y)
}

#[inline]
fn modal_pressed(app: &VelumApp, rect: Rect) -> bool {
    rect_pressed(app, rect)
}

#[inline]
fn hover_fill_color(app: &VelumApp, pal: &Palette) -> Color {
    let t = if app.animations_enabled() {
        app.hover_fade_t.clamp(0.4, 1.0)
    } else {
        1.0
    };
    pal.bg_hover.with_alpha(pal.bg_hover.a * t)
}

fn menu_anim_t(app: &VelumApp) -> f32 {
    if !app.animations_enabled() {
        return 1.0;
    }
    let u = (app.menu_opened_at.elapsed().as_secs_f32() / 0.095).clamp(0.0, 1.0);
    1.0 - (1.0 - u).powi(3)
}

fn modal_anim_t(app: &VelumApp) -> f32 {
    if !app.animations_enabled() {
        return 1.0;
    }
    let u = (app.modal_opened_at.elapsed().as_secs_f32() / 0.12).clamp(0.0, 1.0);
    1.0 - (1.0 - u).powi(3)
}

fn interactive_bg(
    hovered: bool,
    pressed: bool,
    active: bool,
    danger: bool,
    pal: &Palette,
) -> Option<Color> {
    if danger {
        if pressed {
            Some(theme::ACCENT_RED_PRESSED)
        } else if hovered {
            Some(theme::ACCENT_RED_BG)
        } else {
            None
        }
    } else if pressed {
        Some(pal.bg_pressed)
    } else if active {
        Some(pal.bg_nav_active)
    } else if hovered {
        Some(pal.bg_hover)
    } else {
        None
    }
}

fn draw_sidebar(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pal: &Palette) {
    if rect.w <= 1.0 {
        return;
    }
    gfx.fill_rect(rect, pal.bg_sidebar);
    push_hit(app, rect, HitAction::SidebarBackground, CursorKind::Arrow, None);
    gfx.draw_line(
        rect.x + rect.w - 0.5,
        rect.y,
        rect.x + rect.w - 0.5,
        rect.y + rect.h,
        pal.border_subtle,
        1.0,
    );

    gfx.push_clip(rect);
    let collapsed = rect.w < 120.0;
    let mut top_y = rect.y + 12.0;

    if collapsed {
        let btn = Rect::new(rect.x + (rect.w - 28.0) * 0.5, top_y, 28.0, 26.0);
        let hovered = ui_hovered(app, btn);
        let pressed = ui_pressed(app, btn);
        if let Some(bg) = interactive_bg(hovered, pressed, false, false, pal) {
            gfx.fill_rounded_rect(btn, 6.0, bg);
        }
        draw_sidebar_toggle_icon(
            gfx,
            btn,
            true,
            if hovered || pressed { pal.text_primary } else { pal.text_muted },
        );
        push_hit(app, btn, HitAction::SidebarToggle, CursorKind::Pointer, Some("Expand Sidebar"));
    } else {
        let logo_r = Rect::new(rect.x + 18.0, top_y + 4.0, 18.0, 18.0);
        let logo_col = if pal.is_dark { Color::rgb(0xF3, 0xF3, 0xF3) } else { Color::rgb(0x18, 0x18, 0x1B) };
        gfx.draw_velum_logo(logo_r, logo_col);
        let btn = Rect::new(rect.x + rect.w - 36.0, top_y, 26.0, 26.0);
        let hovered = ui_hovered(app, btn);
        let pressed = ui_pressed(app, btn);
        if let Some(bg) = interactive_bg(hovered, pressed, false, false, pal) {
            gfx.fill_rounded_rect(btn, 6.0, bg);
        }
        draw_sidebar_toggle_icon(
            gfx,
            btn,
            false,
            if hovered || pressed { pal.text_primary } else { pal.text_muted },
        );
        push_hit(app, btn, HitAction::SidebarToggle, CursorKind::Pointer, Some("Collapse Sidebar"));
    }
    top_y += 32.0;

    let items_rect = Rect::new(rect.x, top_y, rect.w, (rect.y + rect.h - top_y - 4.0).max(20.0));
    let mut sb_total_h = 0.0_f32;
    for (section_idx, (title, items)) in app.sidebar_groups.iter().enumerate() {
        if *title == "TAGS" && !app.show_tags {
            continue;
        }
        if section_idx > 0 {
            sb_total_h += 7.0;
        }
        if !title.is_empty() && !collapsed {
            sb_total_h += 18.0;
        }
        for item in items {
            let has_storage = !collapsed
                && app.settings.show_sidebar_drive_storage
                && if item.id.starts_with("cloud-") {
                    item.id
                        .strip_prefix("cloud-")
                        .and_then(|s| s.parse::<usize>().ok())
                        .and_then(|i| app.places.cloud_drives.get(i))
                        .is_some_and(|c| c.quota_used_bytes.is_some() && c.quota_total_bytes.is_some_and(|t| t > 0))
                } else if let SidebarTarget::Path(ref p) = item.target {
                    app.places.drives.iter().any(|d| {
                        d.total_bytes > 0
                            && d.path
                                .to_string_lossy()
                                .trim_end_matches(['\\', '/'])
                                .eq_ignore_ascii_case(p.to_string_lossy().trim_end_matches(['\\', '/']))
                    })
                } else {
                    false
                };
            sb_total_h += if has_storage { 46.0 } else { 26.0 } + 2.0;
        }
    }
    let sb_max_scroll = (sb_total_h - items_rect.h).max(0.0);
    app.sidebar_max_scroll = sb_max_scroll;
    app.sidebar_scroll_y = app.sidebar_scroll_y.clamp(0.0, sb_max_scroll);
    app.sidebar_target_scroll_y = app.sidebar_target_scroll_y.clamp(0.0, sb_max_scroll);
    let sb_scroll_y = app.sidebar_scroll_y;

    gfx.pop_clip();
    gfx.push_clip(items_rect);
    if app.animations_enabled() {
        if let Some((py, ph)) = app.sidebar_pill {
            if py + ph >= items_rect.y && py <= items_rect.y + items_rect.h {
                gfx.fill_rounded_rect(Rect::new(rect.x + 8.0, py, rect.w - 16.0, ph), 8.0, pal.bg_nav_active);
            }
        }
    }
    let mut active_pill_seen = false;
    let mut y = items_rect.y - sb_scroll_y;

    for (section_idx, (title, items)) in app.sidebar_groups.iter().enumerate() {
        if *title == "TAGS" && !app.show_tags {
            continue;
        }
        if section_idx > 0 {
            y += 7.0;
        }
        if !title.is_empty() && !collapsed {
            if y + 18.0 >= items_rect.y && y <= items_rect.y + items_rect.h {
                gfx.draw_text(
                    title,
                    Rect::new(rect.x + 16.0, y, rect.w - 24.0, 16.0),
                    FontKey::Ui105Semi,
                    pal.text_dim,
                    TextAlign::Left,
                );
            }
            y += 18.0;
        }

        for item in items {
            let drive_storage = if !collapsed && app.settings.show_sidebar_drive_storage {
                if item.id.starts_with("cloud-") {
                    item.id
                        .strip_prefix("cloud-")
                        .and_then(|s| s.parse::<usize>().ok())
                        .and_then(|i| app.places.cloud_drives.get(i))
                        .and_then(|c| {
                            let used = c.quota_used_bytes?;
                            let total = c.quota_total_bytes?;
                            (total > 0).then_some((total.saturating_sub(used), total))
                        })
                } else if let SidebarTarget::Path(ref p) = item.target {
                    app.places
                        .drives
                        .iter()
                        .find(|d| {
                            d.total_bytes > 0
                                && d.path
                                    .to_string_lossy()
                                    .trim_end_matches(['\\', '/'])
                                    .eq_ignore_ascii_case(p.to_string_lossy().trim_end_matches(['\\', '/']))
                        })
                        .map(|d| (d.free_bytes, d.total_bytes))
                } else {
                    None
                }
            } else {
                None
            };
            let row_h = if drive_storage.is_some() { 46.0 } else { 26.0 };
            let active = app.active_nav == item.id;
            if active {
                active_pill_seen = true;
                app.sidebar_pill_target = Some((y, row_h));
            }
            if y + row_h < items_rect.y || y > items_rect.y + items_rect.h {
                y += row_h + 2.0;
                continue;
            }
            let row = Rect::new(rect.x + 8.0, y, rect.w - 16.0, row_h);
            let hovered = ui_hovered(app, row);
            let pressed = ui_pressed(app, row);
            let drag_info = active_drag_info(app);
            let drag_active = drag_info.is_some();
            let drag_from_archive = app.file_drag.as_ref().is_some_and(|d| d.active && d.archive_source.is_some());
            let is_drop_dest = if let Some((paths, mx, my)) = drag_info {
                if row.contains(mx, my) {
                    match &item.target {
                        SidebarTarget::Path(p) => app.cached_is_dir(p) && !crate::app::is_drag_target_forbidden(paths, p),
                        SidebarTarget::RecycleBin => !drag_from_archive,
                        _ => false,
                    }
                } else {
                    false
                }
            } else {
                false
            };
            if is_drop_dest {
                gfx.fill_rounded_rect(row, 8.0, pal.selection_fill);
                gfx.stroke_rounded_rect(row, 8.0, pal.border_focus, 1.2);
            } else if active {
                active_pill_seen = true;
                app.sidebar_pill_target = Some((row.y, row.h));
                if app.sidebar_pill.is_none() || !app.animations_enabled() {
                    app.sidebar_pill = Some((row.y, row.h));
                    gfx.fill_rounded_rect(row, 8.0, pal.bg_nav_active);
                }
            } else if pressed && !drag_active {
                gfx.fill_rounded_rect(row, 8.0, pal.bg_pressed);
            } else if hovered && !drag_active {
                gfx.fill_rounded_rect(row, 8.0, hover_fill_color(app, pal));
            }

            let cloud_brand_bmp = if item.id.starts_with("cloud-") {
                cloud_logo_key(&item.label, pal.is_dark).and_then(|k| app.icon_cache.get(k))
            } else if item.id.starts_with("drive-") {
                let by_path = match &item.target {
                    SidebarTarget::Path(p) => app
                        .cloud_drive_for_path(p)
                        .and_then(|(_, c)| cloud_logo_key(&c.name, pal.is_dark)),
                    _ => None,
                };
                by_path
                    .or_else(|| cloud_logo_key(&item.label, pal.is_dark))
                    .and_then(|k| app.icon_cache.get(k))
            } else {
                None
            };
            let custom_pin_folder = item.id.starts_with("pin-sb-").then(|| {
                let special = match &item.target {
                    SidebarTarget::Path(p) => special_folder_bitmap(app, p),
                    _ => None,
                };
                special
                    .or_else(|| app.icon_cache.get("__folder_jumbo__"))
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
            }).flatten();
            let shell_bmp = cloud_brand_bmp
                .or(custom_pin_folder)
                .or_else(|| app.icon_cache.get(&item.nav_key));

            if collapsed {
                if let Some(bmp) = shell_bmp {
                    let dst = Rect::new(row.x + (row.w - 18.0) * 0.5, row.y + (row.h - 18.0) * 0.5, 18.0, 18.0);
                    draw_bitmap_fit(gfx, bmp, dst, 1.0);
                } else if item.id.starts_with("cloud-") && item.label.to_ascii_lowercase().contains("onedrive") {
                    let dst = Rect::new(row.x + (row.w - 18.0) * 0.5, row.y + (row.h - 18.0) * 0.5, 18.0, 18.0);
                    if let Some(bmp) = app.icon_cache.get("stock:onedrive") {
                        draw_bitmap_fit(gfx, bmp, dst, 1.0);
                    } else {
                        draw_onedrive_cloud_icon(gfx, dst);
                    }
                } else if item.id == "cloud" {
                    let dst = Rect::new(row.x + (row.w - 18.0) * 0.5, row.y + (row.h - 18.0) * 0.5, 18.0, 18.0);
                    draw_filled_cloud_icon(gfx, dst, pal.is_dark, active);
                } else {
                    let color = item.dot_color.unwrap_or(if active { pal.text_primary } else { pal.text_muted });
                    gfx.draw_text(item.icon, row, FontKey::Icon14, color, TextAlign::Center);
                }
            } else {
                let left_pad = if item.indent { 28.0 } else { 10.0 };
                let icon_r = Rect::new(row.x + left_pad, row.y, 18.0, row.h);
                if let Some(bmp) = shell_bmp {
                    let dst = Rect::new(icon_r.x + 1.0, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
                    draw_bitmap_fit(gfx, bmp, dst, 1.0);
                } else if item.id.starts_with("cloud-") && item.label.to_ascii_lowercase().contains("onedrive") {
                    let dst = Rect::new(icon_r.x + 1.0, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
                    if let Some(bmp) = app.icon_cache.get("stock:onedrive") {
                        draw_bitmap_fit(gfx, bmp, dst, 1.0);
                    } else {
                        draw_onedrive_cloud_icon(gfx, dst);
                    }
                } else if let Some(dot_col) = item.dot_color {
                    let dot_r = Rect::new(icon_r.x + 4.0, icon_r.y + (icon_r.h - 10.0) * 0.5, 10.0, 10.0);
                    gfx.fill_rounded_rect(dot_r, 5.0, dot_col);
                } else if item.id == "home" {
                    gfx.draw_text(
                        item.icon,
                        icon_r,
                        FontKey::Icon14,
                        theme::ACCENT_CYAN,
                        TextAlign::Center,
                    );
                } else if item.id == "cloud" {
                    let dst = Rect::new(icon_r.x + 1.0, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
                    draw_filled_cloud_icon(gfx, dst, pal.is_dark, active);
                } else {
                    gfx.draw_text(
                        item.icon,
                        icon_r,
                        FontKey::Icon14,
                        if active { pal.text_primary } else { pal.text_muted },
                        TextAlign::Center,
                    );
                }
                let is_ejectable_drive = if item.id.starts_with("drive-") {
                    if let SidebarTarget::Path(ref p) = item.target {
                        app.places.drives.iter().any(|d| d.is_ejectable && d.path == *p)
                    } else {
                        false
                    }
                } else {
                    false
                };
                let eject_pad = if is_ejectable_drive && hovered { 22.0 } else { 0.0 };
                let is_pinned_item = item.id.starts_with("pin-sb-");
                let pin_pad = if is_pinned_item { 20.0 } else { 0.0 };
                let text_x = row.x + left_pad + 26.0;
                let text_w = (row.w - left_pad - 32.0 - pin_pad - eject_pad).max(20.0);
                if let Some((free_b, total_b)) = drive_storage {
                    let label_r = Rect::new(text_x, row.y + 4.0, text_w, 16.0);
                    gfx.draw_text(
                        &item.label,
                        label_r,
                        FontKey::Ui12,
                        if active { pal.text_primary } else { pal.text_secondary },
                        TextAlign::Left,
                    );
                    let used_b = total_b.saturating_sub(free_b);
                    let used_ratio = (used_b as f64 / total_b as f64).clamp(0.0, 1.0) as f32;
                    let bar_w = (text_w - 4.0).max(24.0);
                    let bar_r = Rect::new(text_x, row.y + 23.0, bar_w, 4.0);
                    let track_col = if pal.is_dark {
                        Color::rgba(255, 255, 255, 0.14)
                    } else {
                        Color::rgba(0, 0, 0, 0.11)
                    };
                    gfx.fill_rounded_rect(bar_r, 2.0, track_col);
                    let fill_w = (bar_r.w * used_ratio).max(if used_ratio > 0.0 { 3.0 } else { 0.0 });
                    let fill_col = if used_ratio >= 0.90 {
                        Color::rgb(0xd1, 0x34, 0x38)
                    } else {
                        Color::rgb(0x00, 0x78, 0xd4)
                    };
                    gfx.fill_rounded_rect(Rect::new(bar_r.x, bar_r.y, fill_w, bar_r.h), 2.0, fill_col);
                    let fmt_cap = |b: u64| -> String {
                        let tb = b as f64 / 1_099_511_627_776.0;
                        let gb = b as f64 / 1_073_741_824.0;
                        if tb >= 1.0 {
                            if (tb - tb.round()).abs() < 0.05 {
                                format!("{:.0} TB", tb.round())
                            } else {
                                format!("{:.1} TB", tb)
                            }
                        } else if gb >= 100.0 {
                            format!("{:.0} GB", gb)
                        } else if gb >= 1.0 {
                            format!("{:.1} GB", gb)
                        } else {
                            format_size(b)
                        }
                    };
                    let cap_txt = format!("{} / {}", fmt_cap(used_b), fmt_cap(total_b));
                    gfx.draw_text(&cap_txt, Rect::new(text_x, row.y + 29.0, text_w, 13.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
                } else {
                    let label_r = Rect::new(text_x, row.y, text_w, row.h);
                    gfx.draw_text(
                        &item.label,
                        label_r,
                        if active { FontKey::Ui125Semi } else { FontKey::Ui125 },
                        if active { pal.text_primary } else { pal.text_secondary },
                        TextAlign::Left,
                    );
                }
                if is_pinned_item {
                    let pin_r = Rect::new(row.x + row.w - 24.0, row.y, 16.0, row.h);
                    gfx.draw_text(
                        theme::icons::PIN,
                        pin_r,
                        FontKey::Icon10,
                        if active { pal.text_secondary } else { pal.text_dim },
                        TextAlign::Center,
                    );
                }
            }
            let hy0 = row.y.max(items_rect.y);
            let hy1 = (row.y + row.h).min(items_rect.y + items_rect.h);
            if hy1 > hy0 {
                push_hit_vec(
                    &mut app.hits,
                    Rect::new(row.x, hy0, row.w, hy1 - hy0),
                    HitAction::SidebarSelect(item.id.clone()),
                    CursorKind::Pointer,
                    None,
                );
            }
            let drag_active = active_drag_info(app).is_some();
            if !drag_active && !collapsed && hovered && item.id.starts_with("drive-") && row.w > 48.0 && hy1 > hy0 {
                if let SidebarTarget::Path(ref p) = item.target {
                    if app.places.drives.iter().any(|d| d.is_ejectable && d.path == *p) {
                        let ej_r = Rect::new(row.x + row.w - 22.0, row.y + (row.h - 18.0) * 0.5, 18.0, 18.0);
                        let ej_y0 = ej_r.y.max(items_rect.y);
                        let ej_y1 = (ej_r.y + ej_r.h).min(items_rect.y + items_rect.h);
                        let ej_hov = ui_hovered(app, ej_r);
                        if ej_hov {
                            gfx.fill_rounded_rect(ej_r, 4.0, pal.bg_nav_active);
                        }
                        draw_eject_icon(
                            gfx,
                            Rect::new(ej_r.x + 2.0, ej_r.y + 2.0, 14.0, 14.0),
                            if ej_hov { pal.text_primary } else { pal.text_secondary },
                        );
                        if ej_y1 > ej_y0 {
                            push_hit_vec(
                                &mut app.hits,
                                Rect::new(ej_r.x, ej_y0, ej_r.w, ej_y1 - ej_y0),
                                HitAction::CtxEjectDrive(p.clone()),
                                CursorKind::Pointer,
                                Some("Eject"),
                            );
                        }
                    }
                }
            }
            y += row_h + 2.0;
        }
    }
    if !active_pill_seen {
        app.sidebar_pill = None;
        app.sidebar_pill_target = None;
    }

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, items_rect, sb_total_h, sb_scroll_y, Some(ScrollTarget::Sidebar), pal);
}

fn draw_tab_bar(
    app: &mut VelumApp,
    gfx: &Renderer,
    bar: Rect,
    strip: Rect,
    win_ctrl: Rect,
    pal: &Palette,
) {
    gfx.fill_rect(bar, pal.bg_tab_bar);

    push_hit(app, strip, HitAction::CaptionDrag, CursorKind::Arrow, None);

    let tab_count = app.tabs.len().max(1);
    let avail_w = (strip.w - 42.0).max(56.0);
    let tab_w = (avail_w / tab_count as f32).clamp(48.0, 152.0);
    let active_idx = app.tabs.iter().position(|t| t.id == app.active_tab_id).unwrap_or(0);
    let active_x0 = strip.x + active_idx as f32 * tab_w;
    let active_rect = Rect::new(active_x0, bar.y + 6.0, tab_w, bar.h - 6.0);

    let hovered_idx = (0..app.tabs.len()).find(|&idx| {
        let tx = strip.x + idx as f32 * tab_w;
        let x0 = tx.max(strip.x);
        let x1 = (tx + tab_w).min(strip.x + strip.w);
        if x1 <= x0 {
            return false;
        }
        let tr = Rect::new(x0, bar.y + 6.0, x1 - x0, bar.h - 6.0);
        ui_hovered(app, tr)
    });

    let plus_reserve = 34.0;
    let max_tabs_x = (strip.x + strip.w - plus_reserve).max(strip.x);
    let tabs_clip = Rect::new(strip.x, strip.y, (max_tabs_x - strip.x).max(0.0), strip.h);
    gfx.push_clip(tabs_clip);
    gfx.draw_active_tab_shape(active_rect, 10.0, active_idx == 0, pal.bg_tab_active);
    gfx.draw_active_tab_border(tabs_clip, active_rect, 10.0, active_idx == 0, pal.border_subtle, 1.0);
    let tab_drag_info = app
        .tab_drag
        .as_ref()
        .filter(|td| td.active || td.insert_idx.is_some())
        .map(|td| (td.tab_id, td.insert_idx, td.tearoff));
    let mut x = strip.x;
    for i in 0..app.tabs.len() {
        if x >= max_tabs_x {
            break;
        }
        let tab_id = app.tabs[i].id;
        let is_dragged_tearoff = tab_drag_info.is_some_and(|(tid, _, tearoff)| tearoff && tid == tab_id);
        let is_home = app.tabs[i].is_home_view;
        let is_recycle = app.tabs[i].is_recycle_view;
        let is_network = app.tabs[i].is_network_view;
        let has_ftp = app.tabs[i].ftp.is_some();
        let is_cloud = app.tabs[i].is_cloud_view;
        let arc_ext = app.tabs[i].archive.as_ref().map(|arc| {
            arc.archive_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
        });
        let tab_dir = app.tabs[i].dir.clone();
        let tab_title = app.tabs[i].title.clone();
        let is_active = tab_id == app.active_tab_id;
        let tab_rect = Rect::new(x, bar.y + 6.0, tab_w, bar.h - 6.0);
        let hovered = hovered_idx == Some(i);

        let left_inset = if !is_active && i == active_idx + 1 { 11.0 } else { 4.0 };
        let right_inset = if !is_active && active_idx > 0 && i + 1 == active_idx { 11.0 } else { 4.0 };
        let pill_h = (bar.h - 11.0).max(22.0);
        let pill_r = Rect::new(
            tab_rect.x + left_inset,
            bar.y + 7.0,
            (tab_rect.w - left_inset - right_inset).max(20.0),
            pill_h,
        );

        if !is_active {
            if hovered {
                gfx.fill_rounded_rect(pill_r, 6.0, pal.bg_hover);
            }
            let hide_divider = (active_idx > 0 && i == active_idx - 1)
                || hovered_idx == Some(i)
                || hovered_idx == Some(i + 1);
            if !hide_divider {
                gfx.draw_line(
                    tab_rect.x + tab_rect.w,
                    bar.y + 13.0,
                    tab_rect.x + tab_rect.w,
                    bar.y + 27.0,
                    pal.border_subtle,
                    1.0,
                );
            }
        }

        let content_y = bar.y + 6.0;
        let content_h = (bar.h - 9.0).max(20.0);
        let show_icon = !(tab_w < 68.0 && app.tabs.len() > 1);
        let icon_x = if !is_active && i == active_idx + 1 {
            pill_r.x + 6.0
        } else {
            tab_rect.x + 12.0
        };
        let icon_r = Rect::new(icon_x, content_y, if show_icon { 16.0 } else { 0.0 }, content_h);
        if show_icon {
            let tab_bmp = if is_home {
                app.icon_cache.get("nav:home")
            } else if is_recycle {
                app.icon_cache.get("nav:trash")
            } else if is_network || has_ftp {
                app.icon_cache.get("stock:network")
            } else if is_cloud {
                None
            } else if let Some(ref ext) = arc_ext {
                app.icon_cache
                    .get(&format!("ext_sm:{ext}"))
                    .or_else(|| app.icon_cache.get(&format!("ext_lg:{ext}")))
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
            } else {
                special_folder_bitmap(app, &tab_dir)
                    .or_else(|| app.icon_cache.get("__folder_full_sm__"))
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
                    .or_else(|| app.icon_cache.get("__folder_full_jumbo__"))
                    .or_else(|| app.icon_cache.get("__folder_jumbo__"))
            };
            if let Some(bmp) = tab_bmp {
                let dst = Rect::new(icon_r.x, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
                draw_bitmap_fit(gfx, bmp, dst, 1.0);
            } else if is_cloud {
                let dst = Rect::new(icon_r.x, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
                draw_filled_cloud_icon(gfx, dst, pal.is_dark, is_active);
            } else {
                gfx.draw_text(
                    if is_home {
                        theme::icons::HOME
                    } else if is_recycle {
                        theme::icons::TRASH
                    } else if is_cloud {
                        theme::icons::CLOUD
                    } else if is_network || has_ftp {
                        theme::icons::GLOBE
                    } else {
                        theme::icons::FOLDER
                    },
                    icon_r,
                    FontKey::Icon12,
                    if is_home || is_cloud {
                        theme::ACCENT_CYAN
                    } else if is_active {
                        pal.text_body
                    } else {
                        pal.text_muted
                    },
                    TextAlign::Center,
                );
            }
        }

        let close_r = if app.tabs.len() > 1 {
            let close_right = if !is_active && active_idx > 0 && i + 1 == active_idx {
                pill_r.x + pill_r.w - 3.0
            } else {
                tab_rect.x + tab_rect.w - 8.0
            };
            Some(Rect::new(
                close_right - 18.0,
                pill_r.y + (pill_r.h - 18.0) * 0.5,
                18.0,
                18.0,
            ))
        } else {
            None
        };
        let title_x = if show_icon { icon_r.x + 22.0 } else { pill_r.x + 6.0 };
        let title_right = close_r
            .map(|r| r.x - 4.0)
            .unwrap_or_else(|| if !is_active && active_idx > 0 && i + 1 == active_idx { pill_r.x + pill_r.w - 6.0 } else { tab_rect.x + tab_rect.w - 10.0 });
        let title_w = (title_right - title_x).max(0.0);
        if title_w >= 8.0 {
            let title_r = Rect::new(title_x, content_y, title_w, content_h);
            gfx.draw_text(
                &tab_title,
                title_r,
                FontKey::Ui12,
                if is_dragged_tearoff {
                    pal.text_dim
                } else if is_active {
                    pal.text_primary
                } else if hovered {
                    pal.text_body
                } else {
                    pal.text_muted
                },
                TextAlign::Left,
            );
        }

        let vis_x0 = tab_rect.x.max(strip.x);
        let vis_x1 = (tab_rect.x + tab_rect.w).min(strip.x + strip.w);
        if vis_x1 > vis_x0 {
            push_hit(
                app,
                Rect::new(vis_x0, tab_rect.y, vis_x1 - vis_x0, tab_rect.h),
                HitAction::TabActivate(tab_id),
                CursorKind::Pointer,
                None,
            );
        }

        if let Some(close_r) = close_r {
            let cx0 = close_r.x.max(strip.x);
            let cx1 = (close_r.x + close_r.w).min(strip.x + strip.w);
            if cx1 > cx0 {
                let close_hov = ui_hovered(app, close_r);
                let close_press = ui_pressed(app, close_r);
                if is_active || hovered || close_hov || close_press {
                    if let Some(bg) = interactive_bg(close_hov, close_press, false, false, pal) {
                        gfx.fill_rounded_rect(close_r, 4.0, bg);
                    }
                    gfx.draw_text(
                        theme::icons::CLOSE,
                        close_r,
                        FontKey::Icon10,
                        if close_hov || close_press { pal.text_primary } else { pal.text_muted },
                        TextAlign::Center,
                    );
                }
                push_hit(
                    app,
                    Rect::new(cx0, close_r.y, cx1 - cx0, close_r.h),
                    HitAction::TabClose(tab_id),
                    CursorKind::Pointer,
                    Some("Close Tab"),
                );
            }
        }

        x += tab_w;
    }

    gfx.pop_clip();

    gfx.push_clip(strip);
    let plus_x = (x + 8.0).min(strip.x + strip.w - 30.0).max(strip.x + 4.0);
    let plus_r = Rect::new(plus_x, bar.y + 7.0, 26.0, 26.0);
    if plus_r.x + plus_r.w <= strip.x + strip.w {
        let plus_hov = ui_hovered(app, plus_r);
        let plus_press = ui_pressed(app, plus_r);
        if let Some(bg) = interactive_bg(plus_hov, plus_press, false, false, pal) {
            gfx.fill_rounded_rect(plus_r, 6.0, bg);
        }
        gfx.draw_text(
            theme::icons::PLUS,
            plus_r,
            FontKey::Icon12,
            if plus_hov || plus_press { pal.text_primary } else { pal.text_muted },
            TextAlign::Center,
        );
        push_hit(app, plus_r, HitAction::TabNew, CursorKind::Pointer, Some("New Tab (Ctrl+T)"));
    }
    if let Some((_, insert_idx, tearoff)) = tab_drag_info {
        let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
        if !tearoff {
            if let Some(ins) = insert_idx {
                let ix = (strip.x + (ins.min(app.tabs.len()) as f32) * tab_w)
                    .clamp(strip.x + 2.0, strip.x + strip.w - 4.0);
                let ind_r = Rect::new(ix - 1.25, bar.y + 7.0, 2.5, (bar.h - 11.0).max(16.0));
                gfx.fill_rounded_rect(ind_r, 1.25, accent);
                gfx.fill_ellipse(ix, bar.y + 7.5, 3.0, 3.0, accent);
            }
        } else {
            let pill_lbl = "Open in new window";
            let pw = (gfx.measure_text(pill_lbl, FontKey::Ui11) + 28.0).min((strip.w - 16.0).max(64.0));
            if pw >= 80.0 {
                let pr = Rect::new((strip.x + strip.w - pw - 6.0).max(strip.x + 4.0), bar.y + 8.0, pw, 22.0);
                gfx.fill_rounded_rect(pr, 6.0, accent.with_alpha(0.18));
                gfx.stroke_rounded_rect(pr, 6.0, accent.with_alpha(0.60), 1.0);
                gfx.draw_text(theme::icons::OPEN_NEW_WINDOW, Rect::new(pr.x + 6.0, pr.y, 14.0, pr.h), FontKey::Icon10, accent, TextAlign::Center);
                gfx.draw_text(pill_lbl, Rect::new(pr.x + 21.0, pr.y, pr.w - 26.0, pr.h), FontKey::Ui11, pal.text_primary, TextAlign::Left);
            }
        }
    }
    gfx.pop_clip();

    if bar.x + bar.w > max_tabs_x {
        gfx.draw_line(
            max_tabs_x,
            bar.y + bar.h - 0.5,
            bar.x + bar.w,
            bar.y + bar.h - 0.5,
            pal.border_subtle,
            1.0,
        );
    }

    let btn_w = win_ctrl.w / 3.0;
    let btns = [
        (theme::icons::MINUS, HitAction::WinMinimize, false),
        (
            if app.is_maximized { theme::icons::RESTORE } else { theme::icons::MAXIMIZE },
            HitAction::WinMaximize,
            false,
        ),
        (theme::icons::CLOSE, HitAction::WinClose, true),
    ];
    for (idx, (icon, action, is_close)) in btns.into_iter().enumerate() {
        let r = Rect::new(win_ctrl.x + idx as f32 * btn_w, win_ctrl.y, btn_w, win_ctrl.h);
        let fill_r = Rect::new(r.x, r.y, r.w, (r.h - 1.0).max(0.0));
        let hov = ui_hovered(app, r);
        let press = ui_pressed(app, r);
        if press {
            gfx.fill_rect(
                fill_r,
                if is_close {
                    Color::rgba(196, 15, 29, 0.96)
                } else {
                    pal.bg_pressed
                },
            );
        } else if hov {
            gfx.fill_rect(
                fill_r,
                if is_close {
                    Color::rgba(232, 17, 35, 0.90)
                } else {
                    pal.bg_hover
                },
            );
        }
        gfx.draw_text(
            icon,
            fill_r,
            FontKey::Icon10,
            if (hov || press) && is_close {
                Color::rgb(255, 255, 255)
            } else if hov || press {
                pal.text_primary
            } else {
                pal.text_muted
            },
            TextAlign::Center,
        );
        push_hit(app, r, action, CursorKind::Pointer, None);
    }
}

fn draw_toolbar(app: &mut VelumApp, gfx: &Renderer, layout: &ShellLayout, pal: &Palette) {
    let tb = layout.toolbar;
    gfx.fill_rect(tb, pal.bg_toolbar);
    push_hit(app, tb, HitAction::ToolbarBackground, CursorKind::Arrow, None);
    gfx.draw_line(tb.x, tb.y + tb.h - 0.5, tb.x + tb.w, tb.y + tb.h - 0.5, pal.border_subtle, 1.0);

    let back_r = Rect::new(layout.nav_btns.x, layout.nav_btns.y, 22.0, 28.0);
    let fwd_r = Rect::new(layout.nav_btns.x + 22.0, layout.nav_btns.y, 22.0, 28.0);
    let up_r = Rect::new(layout.nav_btns.x + 44.0, layout.nav_btns.y, 22.0, 28.0);
    let ref_r = Rect::new(layout.nav_btns.x + 66.0, layout.nav_btns.y, 22.0, 28.0);
    let can_back = if app.active_pane_idx == 0 {
        app.active_tab().map(|t| !t.back.is_empty()).unwrap_or(false)
    } else {
        !app.active_pane().back.is_empty()
    };
    let can_fwd = if app.active_pane_idx == 0 {
        app.active_tab().map(|t| !t.forward.is_empty()).unwrap_or(false)
    } else {
        !app.active_pane().forward.is_empty()
    };
    let can_up = {
        let p = app.active_pane();
        !p.is_home_view
            && (p.dir.parent().is_some()
                || p.archive.is_some()
                || p.ftp.is_some()
                || p.is_recycle_view
                || p.is_cloud_view
                || p.is_network_view
                || p.active_tag_view.is_some()
                || p.is_search_mode)
    };

    for (r, icon, enabled, act, tip) in [
        (back_r, theme::icons::CHEVRON_LEFT, can_back, HitAction::NavBack, Some("Back (Alt+Left)")),
        (fwd_r, theme::icons::CHEVRON_RIGHT, can_fwd, HitAction::NavForward, Some("Forward (Alt+Right)")),
        (up_r, theme::icons::ARROW_UP, can_up, HitAction::NavUp, Some("Up to parent (Alt+Up)")),
        (ref_r, theme::icons::REFRESH, true, HitAction::NavRefresh, Some("Refresh (F5)")),
    ] {
        let hov = enabled && ui_hovered(app, r);
        let press = enabled && ui_pressed(app, r);
        if let Some(bg) = interactive_bg(hov, press, false, false, pal) {
            gfx.fill_rounded_rect(r, 6.0, bg);
        }
        gfx.draw_text(
            icon,
            r,
            FontKey::Icon12,
            if !enabled {
                pal.text_dim.with_alpha(0.55)
            } else if hov || press {
                pal.text_primary
            } else {
                pal.text_muted
            },
            TextAlign::Center,
        );
        if enabled {
            push_hit(app, r, act, CursorKind::Pointer, tip);
        }
    }

    let addr = layout.address_bar;
    let addr_hov = ui_hovered(app, addr);
    if app.focus == FocusField::PathInput {
        gfx.fill_rounded_rect(addr, 6.0, pal.bg_input_focus);
        gfx.stroke_rounded_rect(addr, 6.0, pal.border_focus, 1.0);
        let text_r = Rect::new(addr.x + 8.0, addr.y, (addr.w - 16.0).max(20.0), addr.h);
        app.path_input.draw(gfx, text_r, FontKey::Ui12, pal);
        push_hit(app, addr, HitAction::AddressBarEdit, CursorKind::Text, None);
    } else {
        if addr_hov {
            gfx.fill_rounded_rect(addr, 6.0, pal.bg_hover);
        }
        push_hit(app, addr, HitAction::AddressBarEdit, CursorKind::Text, None);

        let segments = app.active_breadcrumb_segments();
        gfx.push_clip(addr);
        let mut bx = addr.x + 8.0;
        let max_bx = addr.x + addr.w - 34.0;
        for (i, (label, seg_path)) in segments.iter().enumerate() {
            let is_last = i + 1 == segments.len();
            let w = (gfx.measure_text(label, FontKey::Ui12Medium) + 10.0).min(180.0);
            if bx + w > max_bx && !is_last {
                bx += 4.0;
                continue;
            }
            let avail_seg_w = (max_bx - bx).max(0.0);
            if avail_seg_w < 12.0 {
                break;
            }
            let seg_r = Rect::new(bx, addr.y + 2.0, w.min(avail_seg_w), addr.h - 4.0);
            let seg_hov = ui_hovered(app, seg_r);
            let is_drop_seg = crate::fs::archive::ArchiveLocation::parse_history(seg_path).is_none()
                && is_drag_drop_dir(app, seg_r, seg_path);
            if is_drop_seg {
                gfx.fill_rounded_rect(seg_r, 4.0, pal.selection_fill);
                gfx.stroke_rounded_rect(seg_r, 4.0, pal.border_focus, 1.0);
            } else if seg_hov && !is_last {
                gfx.fill_rounded_rect(seg_r, 4.0, pal.bg_hover);
            }
            gfx.draw_text(
                label,
                seg_r,
                if is_last { FontKey::Ui125Semi } else { FontKey::Ui12Medium },
                if is_last { pal.text_primary } else if seg_hov { pal.text_body } else { pal.text_muted },
                TextAlign::Center,
            );
            push_hit(app, seg_r, HitAction::BreadcrumbSegment(i), CursorKind::Pointer, None);
            bx += seg_r.w;

            if !is_last && bx + 15.0 < max_bx {
                let chev_r = Rect::new(bx, addr.y + 3.0, 14.0, addr.h - 6.0);
                let chov = ui_hovered(app, chev_r);
                let cpress = ui_pressed(app, chev_r);
                if let Some(bg) = interactive_bg(chov, cpress, false, false, pal) {
                    gfx.fill_rounded_rect(chev_r, 4.0, bg);
                }
                gfx.draw_text(
                    theme::icons::CHEVRON_RIGHT,
                    chev_r,
                    FontKey::Icon10,
                    if chov || cpress { pal.text_primary } else { pal.text_dim },
                    TextAlign::Center,
                );
                push_hit(app, chev_r, HitAction::BreadcrumbChev(i), CursorKind::Pointer, Some("Subfolders"));
                bx += 14.0;
            }
        }

        if addr_hov {
            let copy_r = Rect::new((bx + 4.0).min(addr.x + addr.w - 24.0), addr.y + 3.0, 20.0, 20.0);
            let chov = ui_hovered(app, copy_r);
            let cpress = ui_pressed(app, copy_r);
            if let Some(bg) = interactive_bg(chov, cpress, false, false, pal) {
                gfx.fill_rounded_rect(copy_r, 4.0, bg);
            }
            gfx.draw_text(
                theme::icons::COPY,
                copy_r,
                FontKey::Icon12,
                if chov || cpress { pal.text_primary } else { pal.text_muted },
                TextAlign::Center,
            );
            push_hit(app, copy_r, HitAction::CopyCurrentPath, CursorKind::Pointer, Some("Copy Path"));
        }
        gfx.pop_clip();
    }

    if app.active_pane().is_search_mode && app.active_pane().loading && addr.w >= 40.0 {
        static PROG_EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let origin = *PROG_EPOCH.get_or_init(std::time::Instant::now);
        let cycle = 1.9_f64;
        let phase = (origin.elapsed().as_secs_f64() % cycle) / cycle;

        let ease_out_cubic = |u: f32| -> f32 {
            let v = 1.0 - u.clamp(0.0, 1.0);
            1.0 - v * v * v
        };
        let ease_in_out_cubic = |u: f32| -> f32 {
            let x = u.clamp(0.0, 1.0);
            if x < 0.5 {
                4.0 * x * x * x
            } else {
                1.0 - (-2.0 * x + 2.0).powi(3) * 0.5
            }
        };

        let bar_h = 2.0;
        let track_r = Rect::new(addr.x + 2.0, addr.y + addr.h - bar_h, (addr.w - 4.0).max(1.0), bar_h);
        let accent = app.settings.selection_accent.swatch_color(pal.is_dark);

        gfx.push_clip(addr);
        gfx.fill_rect(track_r, accent.with_alpha(0.14));

        let draw_seg = |start_t: f32, end_t: f32, alpha: f32| {
            let x0 = (track_r.x + track_r.w * start_t).max(track_r.x);
            let x1 = (track_r.x + track_r.w * end_t).min(track_r.x + track_r.w);
            if x1 > x0 + 0.5 {
                gfx.fill_rounded_rect(Rect::new(x0, track_r.y, x1 - x0, bar_h), 1.0, accent.with_alpha(alpha));
            }
        };

        if !app.animations_enabled() {
            draw_seg(0.0, 1.0, 0.72);
        } else {
            let p1 = (phase as f32 / 0.68).clamp(0.0, 1.0);
            if phase < 0.72 {
                let lead = ease_out_cubic((p1 * 1.15).clamp(0.0, 1.0));
                let tail = ease_in_out_cubic(((p1 - 0.16) / 0.84).clamp(0.0, 1.0));
                let fade = if phase > 0.64 { 1.0 - (phase as f32 - 0.64) / 0.08 } else { 1.0 };
                draw_seg(tail, lead, 0.92 * fade.clamp(0.0, 1.0));
            }

            if phase > 0.42 {
                let p2 = ((phase as f32 - 0.42) / 0.58).clamp(0.0, 1.0);
                let lead2 = ease_out_cubic((p2 * 1.12).clamp(0.0, 1.0));
                let tail2 = ease_in_out_cubic(((p2 - 0.22) / 0.78).clamp(0.0, 1.0));
                draw_seg(tail2, lead2, 0.85);
            }
        }

        gfx.pop_clip();
    }

    let sb = layout.search_box;
    if sb.w >= 44.0 {
        let sb_focus = app.focus == FocusField::SearchInput;
        let sb_hov = ui_hovered(app, sb);
        gfx.fill_rounded_rect(
            sb,
            6.0,
            if sb_focus { pal.bg_input_focus } else if sb_hov { pal.bg_hover } else { pal.bg_input },
        );
        gfx.stroke_rounded_rect(
            sb,
            6.0,
            if sb_focus { pal.border_focus } else { pal.border_subtle },
            1.0,
        );
        gfx.draw_text(
            theme::icons::SEARCH,
            Rect::new(sb.x + 6.0, sb.y, 16.0, sb.h),
            FontKey::Icon12,
            pal.text_muted,
            TextAlign::Center,
        );
        let search_text_r = Rect::new(sb.x + 25.0, sb.y, (sb.w - 32.0).max(20.0), sb.h);
        app.search_input.draw(gfx, search_text_r, FontKey::Ui115, pal);
        push_hit(app, sb, HitAction::SearchBoxClick, CursorKind::Text, None);
    }
}

fn draw_search_chips_bar(app: &mut VelumApp, gfx: &Renderer, bar: Rect, pal: &Palette) {
    gfx.fill_rect(bar, pal.bg_subtoolbar);
    gfx.draw_line(bar.x, bar.y + bar.h - 0.5, bar.x + bar.w, bar.y + bar.h - 0.5, pal.border_subtle, 1.0);
    push_hit(app, bar, HitAction::ToolbarBackground, CursorKind::Arrow, None);
    gfx.push_clip(bar);

    let q_text = app.search_input.text.clone();
    let regex_on = app.active_pane().search_regex_mode;
    let saved_searches = app.settings.saved_searches.clone();
    let accent = app.settings.selection_accent.swatch_color(pal.is_dark);

    let has_tok = |tok: &str| -> bool {
        q_text.split_whitespace().any(|t| t.eq_ignore_ascii_case(tok))
    };

    let mut cx = bar.x + 14.0;
    let cy = bar.y + 4.0;
    let ch = 20.0;
    let max_x = bar.x + bar.w - 12.0;

    let mut draw_chip = |cx: &mut f32, label: &str, active: bool, act: HitAction, tip: &'static str| -> bool {
        let w = gfx.measure_text(label, FontKey::Ui11) + 14.0;
        if *cx + w > max_x {
            return false;
        }
        let r = Rect::new(*cx, cy, w, ch);
        let hov = ui_hovered(app, r);
        let press = ui_pressed(app, r);
        if active {
            gfx.fill_rounded_rect(r, 5.0, accent.with_alpha(0.18));
            gfx.stroke_rounded_rect(r, 5.0, accent.with_alpha(0.55), 1.0);
        } else if let Some(bg) = interactive_bg(hov, press, false, false, pal) {
            gfx.fill_rounded_rect(r, 5.0, bg);
        } else {
            gfx.fill_rounded_rect(r, 5.0, pal.bg_input);
        }
        gfx.draw_text(
            label,
            r,
            FontKey::Ui11,
            if active {
                pal.text_primary
            } else if hov || press {
                pal.text_primary
            } else {
                pal.text_secondary
            },
            TextAlign::Center,
        );
        push_hit(app, r, act, CursorKind::Pointer, Some(tip));
        *cx += w + 5.0;
        true
    };

    for (label, tok, tip) in [
        ("Folders", "kind:folder", "Filter folders"),
        ("Docs", "kind:doc", "Filter documents"),
        ("Images", "kind:image", "Filter images"),
        ("Code", "kind:code", "Filter code files"),
        (">10MB", "size:>10mb", "Filter files larger than 10 MB"),
        ("Today", "modified:today", "Filter modified today"),
    ] {
        if !draw_chip(&mut cx, label, has_tok(tok), HitAction::ToggleSearchChip(tok), tip) {
            break;
        }
    }

    if cx + 10.0 < max_x {
        gfx.draw_line(cx, bar.y + 6.0, cx, bar.y + bar.h - 6.0, pal.border_subtle, 1.0);
        cx += 6.0;
    }

    let _ = draw_chip(&mut cx, ".*", regex_on, HitAction::ToggleSearchRegex, "Toggle Regex Search");

    if !q_text.trim().is_empty() && cx + 56.0 < max_x {
        let save_w = 50.0;
        let sr = Rect::new(cx, cy, save_w, ch);
        let shov = ui_hovered(app, sr);
        let spress = ui_pressed(app, sr);
        if let Some(bg) = interactive_bg(shov, spress, false, false, pal) {
            gfx.fill_rounded_rect(sr, 5.0, bg);
        } else {
            gfx.fill_rounded_rect(sr, 5.0, pal.bg_input);
        }
        gfx.draw_text(theme::icons::STAR, Rect::new(sr.x + 5.0, sr.y, 12.0, sr.h), FontKey::Icon10, theme::ACCENT_AMBER, TextAlign::Center);
        gfx.draw_text("Save", Rect::new(sr.x + 17.0, sr.y, sr.w - 20.0, sr.h), FontKey::Ui11, if shov || spress { pal.text_primary } else { pal.text_secondary }, TextAlign::Left);
        push_hit(app, sr, HitAction::SaveCurrentSearch, CursorKind::Pointer, Some("Save current search"));
        cx += save_w + 5.0;
    }

    for (idx, saved) in saved_searches.iter().enumerate() {
        let lbl = if saved.name.trim().is_empty() {
            saved.query.as_str()
        } else {
            saved.name.as_str()
        };
        let text_w = gfx.measure_text(lbl, FontKey::Ui11).min(120.0);
        let total_w = text_w + 26.0;
        if cx + total_w > max_x {
            break;
        }
        let r = Rect::new(cx, cy, total_w, ch);
        let active = q_text.trim().eq_ignore_ascii_case(saved.query.trim()) && regex_on == saved.regex_mode;
        let hov = ui_hovered(app, r);
        if active {
            gfx.fill_rounded_rect(r, 5.0, accent.with_alpha(0.18));
            gfx.stroke_rounded_rect(r, 5.0, accent.with_alpha(0.55), 1.0);
        } else {
            gfx.fill_rounded_rect(r, 5.0, if hov { pal.bg_hover } else { pal.bg_input });
            gfx.stroke_rounded_rect(r, 5.0, pal.border_subtle, 0.8);
        }
        gfx.draw_text(
            lbl,
            Rect::new(r.x + 7.0, r.y, text_w, r.h),
            FontKey::Ui11,
            if active || hov { pal.text_primary } else { pal.text_secondary },
            TextAlign::Left,
        );
        push_hit(app, r, HitAction::ApplySavedSearch(idx), CursorKind::Pointer, Some("Apply saved search"));

        let del_r = Rect::new(r.x + r.w - 17.0, r.y + 2.0, 15.0, 16.0);
        let dhov = ui_hovered(app, del_r);
        if dhov {
            gfx.fill_rounded_rect(del_r, 3.0, pal.bg_pressed);
        }
        gfx.draw_text(
            theme::icons::CLOSE,
            del_r,
            FontKey::Icon10,
            if dhov { theme::ACCENT_RED } else { pal.text_dim },
            TextAlign::Center,
        );
        push_hit(app, del_r, HitAction::DeleteSavedSearch(idx), CursorKind::Pointer, Some("Remove saved search"));
        cx += total_w + 5.0;
    }

    gfx.pop_clip();
}

struct SubToolbarFit {
    show_new: bool,
    show_cut: bool,
    show_copy: bool,
    show_paste: bool,
    show_rename: bool,
    show_share: bool,
    show_delete: bool,
    show_extract: bool,
    show_restore: bool,
    show_restore_all: bool,
    show_recycle_props: bool,
    show_empty_bin: bool,
    show_connect_share: bool,
    show_connect_ftp: bool,
    show_sort: bool,
    show_view: bool,
    show_compare: bool,
    show_split: bool,
    show_preview: bool,
}

impl SubToolbarFit {
    fn compute(bar_w: f32, is_recycle: bool, is_net: bool, dual_pane: bool) -> Self {
        let budget = (bar_w - 36.0).max(0.0);
        let mut f = Self {
            show_new: true,
            show_cut: true,
            show_copy: true,
            show_paste: true,
            show_rename: true,
            show_share: true,
            show_delete: true,
            show_extract: true,
            show_restore: true,
            show_restore_all: true,
            show_recycle_props: true,
            show_empty_bin: true,
            show_connect_share: true,
            show_connect_ftp: true,
            show_sort: true,
            show_view: true,
            show_compare: dual_pane,
            show_split: true,
            show_preview: true,
        };

        let drop_order: &[fn(&mut Self) -> Option<&mut bool>] = if is_recycle {
            &[
                |s| Some(&mut s.show_preview),
                |s| Some(&mut s.show_compare),
                |s| Some(&mut s.show_recycle_props),
                |s| Some(&mut s.show_restore_all),
                |s| Some(&mut s.show_empty_bin),
                |s| Some(&mut s.show_split),
                |s| Some(&mut s.show_view),
                |s| Some(&mut s.show_sort),
                |s| Some(&mut s.show_restore),
            ]
        } else if is_net {
            &[
                |s| Some(&mut s.show_preview),
                |s| Some(&mut s.show_compare),
                |s| Some(&mut s.show_connect_ftp),
                |s| Some(&mut s.show_split),
                |s| Some(&mut s.show_view),
                |s| Some(&mut s.show_sort),
                |s| Some(&mut s.show_connect_share),
            ]
        } else {
            &[
                |s| Some(&mut s.show_preview),
                |s| Some(&mut s.show_compare),
                |s| Some(&mut s.show_extract),
                |s| Some(&mut s.show_split),
                |s| Some(&mut s.show_view),
                |s| Some(&mut s.show_share),
                |s| Some(&mut s.show_rename),
                |s| Some(&mut s.show_delete),
                |s| Some(&mut s.show_paste),
                |s| Some(&mut s.show_copy),
                |s| Some(&mut s.show_cut),
                |s| Some(&mut s.show_sort),
                |s| Some(&mut s.show_new),
            ]
        };

        for pick in drop_order {
            if f.required_width(is_recycle, is_net) <= budget {
                break;
            }
            if let Some(flag) = pick(&mut f) {
                *flag = false;
            }
        }
        f
    }

    fn required_width(&self, is_recycle: bool, is_net: bool) -> f32 {
        let mut left = 0.0;
        if is_recycle {
            if self.show_restore {
                left += 78.0;
            }
            if self.show_restore_all {
                if left > 0.0 {
                    left += 6.0;
                }
                left += 94.0;
            }
            if self.show_recycle_props {
                if left > 0.0 {
                    left += 6.0;
                }
                left += 92.0;
            }
            if self.show_empty_bin {
                if left > 0.0 {
                    left += 6.0;
                }
                left += 134.0;
            }
        } else if is_net {
            if self.show_connect_share {
                left += 126.0;
            }
            if self.show_connect_ftp {
                if left > 0.0 {
                    left += 6.0;
                }
                left += 148.0;
            }
        } else {
            if self.show_new {
                left += 72.0;
            }
            let icon_count = [
                self.show_cut,
                self.show_copy,
                self.show_paste,
                self.show_rename,
                self.show_share,
                self.show_delete,
            ]
            .into_iter()
            .filter(|&b| b)
            .count();
            if icon_count > 0 {
                if left > 0.0 {
                    left += 13.0;
                }
                left += icon_count as f32 * 30.0;
            }
            if self.show_extract {
                if left > 0.0 {
                    left += 11.0;
                }
                left += 92.0;
            }
        }

        let mut right = 28.0;
        if self.show_preview {
            right += 86.0;
        }
        if self.show_compare {
            right += 88.0;
        }
        if self.show_split {
            right += 42.0;
        }
        let has_sort_or_view = self.show_sort || self.show_view;
        if has_sort_or_view {
            right += 11.0;
        }
        if self.show_view {
            right += 82.0;
        }
        if self.show_sort {
            right += 78.0;
        }
        left + right
    }
}

fn draw_subtoolbar(app: &mut VelumApp, gfx: &Renderer, bar: Rect, pal: &Palette) {
    gfx.fill_rect(bar, pal.bg_subtoolbar);
    push_hit(app, bar, HitAction::ToolbarBackground, CursorKind::Arrow, None);
    gfx.draw_line(bar.x, bar.y + bar.h - 0.5, bar.x + bar.w, bar.y + bar.h - 0.5, pal.border_subtle, 1.0);

    let (has_sel, has_zip, view_mode, is_recycle, is_net, has_entries) = {
        let pane = app.active_pane();
        let has_sel = !pane.selected.is_empty();
        let has_zip = pane.archive.is_some()
            || pane
                .primary_selected
                .as_ref()
                .is_some_and(|p| crate::fs::archive::is_extractable_archive(p));
        (has_sel, has_zip, pane.view_mode, pane.is_recycle_view, pane.is_network_view, !pane.visible_entries.is_empty())
    };
    let has_clip = app.cached_has_clipboard_files();
    let fit = SubToolbarFit::compute(bar.w, is_recycle, is_net, app.dual_pane);

    app.anchor_new = Rect::default();
    app.anchor_extract = Rect::default();
    app.anchor_sort = Rect::default();
    app.anchor_view = Rect::default();
    app.anchor_split = Rect::default();

    let mut lx = bar.x + 14.0;
    let by = bar.y + 4.0;
    let bh = bar.h - 8.0;

    if is_recycle {
        if fit.show_restore {
            let res_r = Rect::new(lx, by, 78.0, bh);
            let res_hov = has_sel && ui_hovered(app, res_r);
            let res_press = has_sel && ui_pressed(app, res_r);
            if let Some(bg) = interactive_bg(res_hov, res_press, false, false, pal) {
                gfx.fill_rounded_rect(res_r, 6.0, bg);
            }
            let rcol = if !has_sel {
                pal.text_dim.with_alpha(0.55)
            } else if res_hov || res_press {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            gfx.draw_text(theme::icons::SYNC, Rect::new(res_r.x + 8.0, res_r.y, 16.0, res_r.h), FontKey::Icon12, rcol, TextAlign::Center);
            gfx.draw_text("Restore", Rect::new(res_r.x + 28.0, res_r.y, 46.0, res_r.h), FontKey::Ui12, rcol, TextAlign::Left);
            if has_sel {
                push_hit(app, res_r, HitAction::ToolbarRestoreRecycle, CursorKind::Pointer, Some("Restore Selected"));
            }
            lx += res_r.w + 6.0;
        }
        if fit.show_restore_all {
            let ra_r = Rect::new(lx, by, 94.0, bh);
            let ra_hov = has_entries && ui_hovered(app, ra_r);
            let ra_press = has_entries && ui_pressed(app, ra_r);
            if let Some(bg) = interactive_bg(ra_hov, ra_press, false, false, pal) {
                gfx.fill_rounded_rect(ra_r, 6.0, bg);
            }
            let racol = if !has_entries {
                pal.text_dim.with_alpha(0.55)
            } else if ra_hov || ra_press {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            gfx.draw_text(theme::icons::ARROW_UP, Rect::new(ra_r.x + 8.0, ra_r.y, 16.0, ra_r.h), FontKey::Icon12, racol, TextAlign::Center);
            gfx.draw_text("Restore all", Rect::new(ra_r.x + 28.0, ra_r.y, 62.0, ra_r.h), FontKey::Ui12, racol, TextAlign::Left);
            if has_entries {
                push_hit(app, ra_r, HitAction::ToolbarRestoreAllRecycle, CursorKind::Pointer, Some("Restore all items"));
            }
            lx += ra_r.w + 6.0;
        }
        if fit.show_recycle_props {
            let rp_r = Rect::new(lx, by, 92.0, bh);
            let rp_hov = ui_hovered(app, rp_r);
            let rp_press = ui_pressed(app, rp_r);
            if let Some(bg) = interactive_bg(rp_hov, rp_press, false, false, pal) {
                gfx.fill_rounded_rect(rp_r, 6.0, bg);
            }
            let rpcol = if rp_hov || rp_press { pal.text_primary } else { pal.text_secondary };
            gfx.draw_text(theme::icons::INFO, Rect::new(rp_r.x + 8.0, rp_r.y, 16.0, rp_r.h), FontKey::Icon12, rpcol, TextAlign::Center);
            gfx.draw_text("Properties", Rect::new(rp_r.x + 28.0, rp_r.y, 60.0, rp_r.h), FontKey::Ui12, rpcol, TextAlign::Left);
            push_hit(app, rp_r, HitAction::ToolbarRecycleProperties, CursorKind::Pointer, Some("Recycle Bin properties"));
            lx += rp_r.w + 6.0;
        }
        if fit.show_empty_bin {
            let emp_r = Rect::new(lx, by, 134.0, bh);
            let emp_hov = has_entries && ui_hovered(app, emp_r);
            let emp_press = has_entries && ui_pressed(app, emp_r);
            if let Some(bg) = interactive_bg(emp_hov, emp_press, false, true, pal) {
                gfx.fill_rounded_rect(emp_r, 6.0, bg);
            }
            let ecol = if !has_entries {
                pal.text_dim.with_alpha(0.55)
            } else if emp_hov || emp_press {
                theme::ACCENT_RED
            } else {
                pal.text_secondary
            };
            gfx.draw_text(theme::icons::TRASH, Rect::new(emp_r.x + 8.0, emp_r.y, 16.0, emp_r.h), FontKey::Icon12, ecol, TextAlign::Center);
            gfx.draw_text("Empty Recycle Bin", Rect::new(emp_r.x + 28.0, emp_r.y, 102.0, emp_r.h), FontKey::Ui12, ecol, TextAlign::Left);
            if has_entries {
                push_hit(app, emp_r, HitAction::ToolbarEmptyRecycle, CursorKind::Pointer, Some("Empty Recycle Bin"));
            }
        }
    } else if is_net {
        if fit.show_connect_share {
            let con_r = Rect::new(lx, by, 126.0, bh);
            let con_hov = ui_hovered(app, con_r);
            let con_press = ui_pressed(app, con_r);
            if let Some(bg) = interactive_bg(con_hov, con_press, false, false, pal) {
                gfx.fill_rounded_rect(con_r, 6.0, bg);
            }
            let ccol = if con_hov || con_press { pal.text_primary } else { pal.text_secondary };
            gfx.draw_text(theme::icons::MAP_DRIVE, Rect::new(con_r.x + 8.0, con_r.y, 16.0, con_r.h), FontKey::Icon12, ccol, TextAlign::Center);
            gfx.draw_text("Connect Share", Rect::new(con_r.x + 28.0, con_r.y, 94.0, con_r.h), FontKey::Ui12, ccol, TextAlign::Left);
            push_hit(app, con_r, HitAction::OpenNetworkConnectModal, CursorKind::Pointer, Some("Connect UNC Network Share"));
            lx += con_r.w + 6.0;
        }
        if fit.show_connect_ftp {
            let ftp_r = Rect::new(lx, by, 148.0, bh);
            let ftp_hov = ui_hovered(app, ftp_r);
            let ftp_press = ui_pressed(app, ftp_r);
            if let Some(bg) = interactive_bg(ftp_hov, ftp_press, false, false, pal) {
                gfx.fill_rounded_rect(ftp_r, 6.0, bg);
            }
            let fcol = if ftp_hov || ftp_press { pal.text_primary } else { pal.text_secondary };
            gfx.draw_text(theme::icons::GLOBE, Rect::new(ftp_r.x + 8.0, ftp_r.y, 16.0, ftp_r.h), FontKey::Icon12, theme::ACCENT_CYAN, TextAlign::Center);
            gfx.draw_text("Connect FTP / FTPS", Rect::new(ftp_r.x + 28.0, ftp_r.y, 116.0, ftp_r.h), FontKey::Ui12, fcol, TextAlign::Left);
            push_hit(app, ftp_r, HitAction::OpenFtpConnectModal, CursorKind::Pointer, Some("Connect to FTP / FTPS Server"));
        }
    } else {
        if fit.show_new {
            let new_r = Rect::new(lx, by, 72.0, bh);
            let new_active = matches!(app.active_menu, Some(ActiveMenu::New { .. }));
            draw_toolbar_dropdown_btn(app, gfx, new_r, theme::icons::PLUS, "New", new_active, pal);
            app.anchor_new = new_r;
            push_hit(app, new_r, HitAction::ToolbarNewMenu, CursorKind::Pointer, None);
            lx += new_r.w + 6.0;
        }

        let icon_btns = [
            (fit.show_cut, theme::icons::CUT, HitAction::ToolbarCut, has_sel, false, "Cut (Ctrl+X)"),
            (fit.show_copy, theme::icons::COPY, HitAction::ToolbarCopy, has_sel, false, "Copy (Ctrl+C)"),
            (fit.show_paste, theme::icons::PASTE, HitAction::ToolbarPaste, has_clip, false, "Paste (Ctrl+V)"),
            (fit.show_rename, theme::icons::RENAME, HitAction::ToolbarRename, has_sel, false, "Rename (F2)"),
            (fit.show_share, theme::icons::SHARE, HitAction::ToolbarShare, has_sel, false, "Copy Path"),
            (fit.show_delete, theme::icons::TRASH, HitAction::ToolbarDelete, has_sel, true, "Delete (Del) · Shift+Click permanent"),
        ];
        let any_icon_shown = icon_btns.iter().any(|b| b.0);
        if any_icon_shown {
            if fit.show_new {
                gfx.draw_line(lx, bar.y + 10.0, lx, bar.y + bar.h - 10.0, pal.border_subtle, 1.0);
                lx += 7.0;
            }
            for (vis, icon, act, enabled, danger, tip) in icon_btns {
                if !vis {
                    continue;
                }
                let r = Rect::new(lx, by, 28.0, bh);
                let hov = enabled && ui_hovered(app, r);
                let press = enabled && ui_pressed(app, r);
                if let Some(bg) = interactive_bg(hov, press, false, danger, pal) {
                    gfx.fill_rounded_rect(r, 6.0, bg);
                }
                gfx.draw_text(
                    icon,
                    r,
                    FontKey::Icon14,
                    if !enabled {
                        pal.text_dim.with_alpha(0.55)
                    } else if (hov || press) && danger {
                        theme::ACCENT_RED
                    } else if hov || press {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    },
                    TextAlign::Center,
                );
                if enabled {
                    push_hit(app, r, act, CursorKind::Pointer, Some(tip));
                }
                lx += 30.0;
            }
        }

        if fit.show_extract {
            if fit.show_new || any_icon_shown {
                gfx.draw_line(lx + 2.0, bar.y + 10.0, lx + 2.0, bar.y + bar.h - 10.0, pal.border_subtle, 1.0);
                lx += 9.0;
            }
            let ext_r = Rect::new(lx, by, 92.0, bh);
            app.anchor_extract = ext_r;
            let ext_active = matches!(app.active_menu, Some(ActiveMenu::Extract { .. }));
            if has_zip {
                draw_toolbar_dropdown_btn(app, gfx, ext_r, theme::icons::ARCHIVE, "Extract", ext_active, pal);
                push_hit(app, ext_r, HitAction::ToolbarExtract, CursorKind::Pointer, Some("Extract archive options"));
            } else {
                let dis = pal.text_dim.with_alpha(0.55);
                gfx.draw_text(theme::icons::ARCHIVE, Rect::new(ext_r.x + 8.0, ext_r.y, 16.0, ext_r.h), FontKey::Icon12, dis, TextAlign::Center);
                gfx.draw_text("Extract", Rect::new(ext_r.x + 27.0, ext_r.y, ext_r.w - 42.0, ext_r.h), FontKey::Ui12, dis, TextAlign::Left);
                gfx.draw_text(theme::icons::CHEVRON_DOWN, Rect::new(ext_r.x + ext_r.w - 18.0, ext_r.y, 12.0, ext_r.h), FontKey::Icon10, dis, TextAlign::Center);
            }
        }
    }

    let mut rx = bar.x + bar.w - 14.0;

    if fit.show_preview {
        let prev_r = Rect::new(rx - 82.0, by, 82.0, bh);
        draw_toolbar_toggle_btn(app, gfx, prev_r, theme::icons::PREVIEW, "Preview", app.preview_open, pal);
        push_hit(app, prev_r, HitAction::ToolbarPreviewToggle, CursorKind::Pointer, Some("Toggle Preview (Space)"));
        rx -= prev_r.w + 4.0;
    }

    let more_r = Rect::new(rx - 28.0, by, 28.0, bh);
    app.anchor_more = more_r;
    let more_active = matches!(app.active_menu, Some(ActiveMenu::More { .. }));
    draw_toolbar_icon_btn(app, gfx, more_r, theme::icons::MORE, more_active, pal);
    push_hit(app, more_r, HitAction::ToolbarMoreMenu, CursorKind::Pointer, Some("More Actions"));
    rx -= 32.0;

    if fit.show_split {
        let split_r = Rect::new(rx - 38.0, by, 38.0, bh);
        app.anchor_split = split_r;
        let split_menu_active = matches!(app.active_menu, Some(ActiveMenu::SplitPane { .. }));
        draw_dual_pane_icon_btn(app, gfx, split_r, app.dual_pane || split_menu_active, app.split_vertical, pal);
        push_hit(app, split_r, HitAction::ToolbarSplitMenu, CursorKind::Pointer, Some("Split Pane (Ctrl+\\)"));
        rx -= 42.0;
    }

    if fit.show_compare && app.dual_pane {
        let cmp_active = app.panes.iter().any(|p| p.compare_active);
        let cmp_r = Rect::new(rx - 84.0, by, 84.0, bh);
        draw_toolbar_toggle_btn(app, gfx, cmp_r, theme::icons::SWITCH, "Compare", cmp_active, pal);
        push_hit(app, cmp_r, HitAction::ComparePanesToggle, CursorKind::Pointer, Some("Compare dual panes"));
        rx -= cmp_r.w + 4.0;
    }

    if fit.show_view || fit.show_sort {
        gfx.draw_line(rx - 2.0, bar.y + 10.0, rx - 2.0, bar.y + bar.h - 10.0, pal.border_subtle, 1.0);
        rx -= 8.0;
    }

    if fit.show_view {
        let view_icon = match view_mode {
            ViewMode::List | ViewMode::Details | ViewMode::Content => theme::icons::LIST,
            ViewMode::ExtraLargeIcons
            | ViewMode::LargeIcons
            | ViewMode::MediumIcons
            | ViewMode::SmallIcons
            | ViewMode::Tiles => theme::icons::GRID,
            ViewMode::Columns => theme::icons::COLUMNS,
        };
        let view_r = Rect::new(rx - 78.0, by, 78.0, bh);
        app.anchor_view = view_r;
        let view_active = matches!(app.active_menu, Some(ActiveMenu::View { .. }));
        draw_toolbar_dropdown_btn(app, gfx, view_r, view_icon, "View", view_active, pal);
        push_hit(app, view_r, HitAction::ToolbarViewMenu, CursorKind::Pointer, None);
        rx -= view_r.w + 4.0;
    }

    if fit.show_sort {
        let sort_r = Rect::new(rx - 74.0, by, 74.0, bh);
        app.anchor_sort = sort_r;
        let sort_active = matches!(app.active_menu, Some(ActiveMenu::Sort { .. }));
        draw_toolbar_dropdown_btn(app, gfx, sort_r, theme::icons::SORT, "Sort", sort_active, pal);
        push_hit(app, sort_r, HitAction::ToolbarSortMenu, CursorKind::Pointer, None);
    }
}

fn draw_toolbar_dropdown_btn(
    app: &VelumApp,
    gfx: &Renderer,
    r: Rect,
    icon: &str,
    label: &str,
    active: bool,
    pal: &Palette,
) {
    let hov = ui_hovered(app, r);
    let press = ui_pressed(app, r);
    if let Some(bg) = interactive_bg(hov, press, active, false, pal) {
        gfx.fill_rounded_rect(r, 6.0, bg);
    }
    let col = if active || hov || press { pal.text_primary } else { pal.text_secondary };
    gfx.draw_text(icon, Rect::new(r.x + 8.0, r.y, 16.0, r.h), FontKey::Icon12, col, TextAlign::Center);
    gfx.draw_text(label, Rect::new(r.x + 27.0, r.y, r.w - 42.0, r.h), FontKey::Ui12, col, TextAlign::Left);
    gfx.draw_text(
        theme::icons::CHEVRON_DOWN,
        Rect::new(r.x + r.w - 18.0, r.y, 12.0, r.h),
        FontKey::Icon10,
        if active || hov || press { pal.text_secondary } else { pal.text_muted },
        TextAlign::Center,
    );
}

fn draw_toolbar_toggle_btn(app: &VelumApp, gfx: &Renderer, r: Rect, icon: &str, label: &str, active: bool, pal: &Palette) {
    let hov = ui_hovered(app, r);
    let press = ui_pressed(app, r);
    if let Some(bg) = interactive_bg(hov, press, active, false, pal) {
        gfx.fill_rounded_rect(r, 6.0, bg);
    }
    if active {
        gfx.stroke_rounded_rect(r, 6.0, pal.border_subtle, 1.0);
    }
    let col = if active || hov || press { pal.text_primary } else { pal.text_secondary };
    gfx.draw_text(icon, Rect::new(r.x + 8.0, r.y, 16.0, r.h), FontKey::Icon12, col, TextAlign::Center);
    gfx.draw_text(label, Rect::new(r.x + 28.0, r.y, r.w - 34.0, r.h), FontKey::Ui12, col, TextAlign::Left);
}

fn draw_toolbar_icon_btn(app: &VelumApp, gfx: &Renderer, r: Rect, icon: &str, active: bool, pal: &Palette) {
    let hov = ui_hovered(app, r);
    let press = ui_pressed(app, r);
    if let Some(bg) = interactive_bg(hov, press, active, false, pal) {
        gfx.fill_rounded_rect(r, 6.0, bg);
    }
    gfx.draw_text(
        icon,
        r,
        FontKey::Icon14,
        if active || hov || press { pal.text_primary } else { pal.text_secondary },
        TextAlign::Center,
    );
}

fn draw_dual_pane_icon_btn(app: &VelumApp, gfx: &Renderer, r: Rect, active: bool, vertical: bool, pal: &Palette) {
    let hov = ui_hovered(app, r);
    let press = ui_pressed(app, r);
    if let Some(bg) = interactive_bg(hov, press, active, false, pal) {
        gfx.fill_rounded_rect(r, 6.0, bg);
    }
    let col = if active || hov || press { pal.text_primary } else { pal.text_secondary };
    let box_r = Rect::new(r.x + 7.0, r.y + (r.h - 11.0) * 0.5, 14.0, 11.0);
    gfx.stroke_rounded_rect(box_r, 2.0, col, 1.15);
    if vertical {
        let mid_x = box_r.x + box_r.w * 0.5;
        gfx.draw_line(mid_x, box_r.y + 1.0, mid_x, box_r.y + box_r.h - 1.0, col, 1.15);
    } else {
        let mid_y = box_r.y + box_r.h * 0.5;
        gfx.draw_line(box_r.x + 1.0, mid_y, box_r.x + box_r.w - 1.0, mid_y, col, 1.15);
    }
    gfx.draw_text(
        theme::icons::CHEVRON_DOWN,
        Rect::new(r.x + r.w - 14.0, r.y, 10.0, r.h),
        FontKey::Icon10,
        if active || hov || press { pal.text_secondary } else { pal.text_muted },
        TextAlign::Center,
    );
}

fn draw_split_divider(app: &mut VelumApp, gfx: &Renderer, rect: Rect, vertical: bool, pal: &Palette) {
    let hov = app.resizing_split || ui_hovered(app, rect);
    let cursor = if vertical { CursorKind::ResizeEW } else { CursorKind::ResizeNS };
    if vertical {
        let mx = rect.x + rect.w * 0.5;
        gfx.draw_line(mx, rect.y + 8.0, mx, rect.y + rect.h - 8.0, pal.border_subtle, 1.0);
        if hov {
            let grip = Rect::new(mx - 1.5, rect.y + (rect.h - 36.0) * 0.5, 3.0, 36.0);
            gfx.fill_rounded_rect(grip, 1.5, pal.border_focus);
        }
    } else {
        let my = rect.y + rect.h * 0.5;
        gfx.draw_line(rect.x + 8.0, my, rect.x + rect.w - 8.0, my, pal.border_subtle, 1.0);
        if hov {
            let grip = Rect::new(rect.x + (rect.w - 36.0) * 0.5, my - 1.5, 36.0, 3.0);
            gfx.fill_rounded_rect(grip, 1.5, pal.border_focus);
        }
    }
    push_hit(app, rect, HitAction::SplitDividerDrag, cursor, Some("Drag to resize panes"));
}

fn draw_sidebar_toggle_icon(gfx: &Renderer, r: Rect, collapsed: bool, col: Color) {
    let box_r = Rect::new(r.x + (r.w - 15.0) * 0.5, r.y + (r.h - 12.0) * 0.5, 15.0, 12.0);
    gfx.stroke_rounded_rect(box_r, 2.5, col, 1.2);
    let rail_x = box_r.x + 5.0;
    gfx.draw_line(rail_x, box_r.y + 1.0, rail_x, box_r.y + box_r.h - 1.0, col, 1.2);
    if !collapsed {
        gfx.fill_rect(Rect::new(box_r.x + 1.6, box_r.y + 1.6, 2.6, box_r.h - 3.2), col.with_alpha(0.35));
    }
}

fn draw_git_branch_icon(gfx: &Renderer, r: Rect, col: Color) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let p = |u: f32, v: f32| (ox + u * s, oy + v * s);
    let sw = 1.0_f32;
    let nr = (s * 0.115).clamp(1.3, 1.8);

    let (x0, y0) = p(0.28, 0.22);
    let (x1, y1) = p(0.28, 0.78);
    let (x2, y2) = p(0.74, 0.28);
    gfx.draw_round_line(x0, y0 + nr, x1, y1 - nr, col, sw);
    let (_, elbow_y) = p(0.28, 0.62);
    let (mid_x, mid_y) = p(0.50, 0.50);
    let (turn_x, turn_y) = p(0.74, 0.44);
    gfx.stroke_polyline(&[(x0, elbow_y), (mid_x, mid_y), (turn_x, turn_y), (x2, y2 + nr)], col, sw);
    gfx.stroke_ellipse(x0, y0, nr, nr, col, sw);
    gfx.stroke_ellipse(x1, y1, nr, nr, col, sw);
    gfx.stroke_ellipse(x2, y2, nr, nr, col, sw);
}

fn draw_eject_icon(gfx: &Renderer, r: Rect, col: Color) {
    let s = r.w.min(r.h);
    let ox = r.x + (r.w - s) * 0.5;
    let oy = r.y + (r.h - s) * 0.5;
    let tri = [
        (ox + s * 0.5, oy + s * 0.18),
        (ox + s * 0.84, oy + s * 0.58),
        (ox + s * 0.16, oy + s * 0.58),
    ];
    gfx.fill_polygon(&tri, col);
    gfx.draw_round_line(ox + s * 0.18, oy + s * 0.78, ox + s * 0.82, oy + s * 0.78, col, 1.5);
}

fn draw_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    if pane_idx >= app.panes.len() {
        return;
    }

    let (outer, content_rect, show_close) = if app.dual_pane {
        let outer = rect.inset(5.0, 4.0);
        let is_active = app.active_pane_idx == pane_idx;
        let is_drag_dest = active_drag_info(app)
            .filter(|_| {
                app.file_drag
                    .as_ref()
                    .is_none_or(|d| !d.active || d.src_pane != pane_idx)
            })
            .is_some_and(|(paths, _, _)| {
                let p = &app.panes[pane_idx];
                outer.contains(app.mouse_x, app.mouse_y)
                    && !p.is_home_view
                    && !p.is_recycle_view
                    && !p.is_network_view
                    && !p.is_cloud_view
                    && !p.is_search_mode
                    && p.ftp.is_none()
                    && p.archive.is_none()
                    && p.active_tag_view.is_none()
                    && !crate::app::is_drag_target_forbidden(paths, &p.dir)
            });

        if is_active {
            gfx.fill_rounded_rect(
                Rect::new(outer.x, outer.y + 2.0, outer.w, outer.h),
                10.0,
                pal.shadow.with_alpha(if pal.is_dark { 0.24 } else { 0.08 }),
            );
            let card_fill = if pal.is_dark {
                Color::rgba(255, 255, 255, 0.028)
            } else {
                Color::rgba(255, 255, 255, 0.72)
            };
            gfx.fill_rounded_rect(outer, 9.0, card_fill);
            gfx.stroke_rounded_rect(outer, 9.0, pal.border_focus.with_alpha(0.55), 1.0);
        } else if is_drag_dest {
            gfx.fill_rounded_rect(outer, 9.0, pal.bg_hover);
            gfx.stroke_rounded_rect(outer, 9.0, pal.border_focus, 1.4);
        } else if outer.contains(app.mouse_x, app.mouse_y) {
            gfx.stroke_rounded_rect(outer, 9.0, pal.border_subtle, 1.0);
        }

        let pane_hov = ui_hovered(app, outer);
        (outer, outer.inset(2.0, 2.0), pane_hov)
    } else {
        (rect, rect, false)
    };

    let has_batch_hud = app
        .batch_rename
        .as_ref()
        .map(|b| b.pane_id == pane_idx)
        .unwrap_or(false)
        && !app.panes[pane_idx].is_home_view
        && !app.panes[pane_idx].is_cloud_view
        && !(app.panes[pane_idx].is_network_view && app.panes[pane_idx].network_container.is_none());
    let show_git_bar = app.panes[pane_idx].git_mode
        && app.panes[pane_idx].git.is_some()
        && !app.panes[pane_idx].is_home_view
        && !app.panes[pane_idx].is_recycle_view
        && !app.panes[pane_idx].is_cloud_view
        && !app.panes[pane_idx].is_network_view
        && !app.panes[pane_idx].is_search_mode
        && app.panes[pane_idx].ftp.is_none();
    let git_bar_h = if show_git_bar { 32.0 } else { 0.0 };
    let hud_h = if has_batch_hud {
        if content_rect.w < 560.0 { 96.0 } else { 70.0 }
    } else {
        0.0
    };
    let view_rect = Rect::new(
        content_rect.x,
        content_rect.y + git_bar_h,
        content_rect.w,
        (content_rect.h - hud_h - git_bar_h).max(60.0),
    );

    push_hit(app, content_rect, HitAction::PaneBackground(pane_idx), CursorKind::Arrow, None);
    gfx.push_clip(content_rect);

    if show_git_bar {
        draw_git_mode_bar(
            app,
            gfx,
            Rect::new(content_rect.x, content_rect.y, content_rect.w, git_bar_h),
            pane_idx,
            pal,
        );
    }

    let show_git_tree = show_git_bar && app.panes[pane_idx].git_tree_open;
    let show_git_changes = show_git_bar && !show_git_tree && app.panes[pane_idx].git_changes_only;

    if app.panes[pane_idx].is_home_view && !app.panes[pane_idx].is_search_mode {
        draw_home_pane(app, gfx, content_rect, pane_idx, pal);
    } else if app.panes[pane_idx].is_cloud_view {
        draw_cloud_pane(app, gfx, content_rect, pane_idx, pal);
    } else if app.panes[pane_idx].is_network_view && app.panes[pane_idx].network_container.is_none() {
        draw_network_pane(app, gfx, content_rect, pane_idx, pal);
    } else if show_git_tree {
        draw_git_tree_pane(app, gfx, view_rect, pane_idx, pal);
    } else if show_git_changes {
        draw_git_changes_diff(app, gfx, view_rect, pane_idx, pal);
    } else {
        let view_mode = app.panes[pane_idx].view_mode;
        match view_mode {
            ViewMode::List | ViewMode::Details => draw_list_pane(app, gfx, view_rect, pane_idx, pal),
            ViewMode::Content => draw_content_pane(app, gfx, view_rect, pane_idx, pal),
            ViewMode::ExtraLargeIcons
            | ViewMode::LargeIcons
            | ViewMode::MediumIcons
            | ViewMode::SmallIcons
            | ViewMode::Tiles => draw_grid_pane(app, gfx, view_rect, pane_idx, pal),
            ViewMode::Columns => draw_miller_pane(app, gfx, view_rect, pane_idx, pal),
        }
    }

    if let Some(ref mq) = app.marquee {
        if mq.active && mq.pane_id == pane_idx {
            let x0 = mq.start_x.min(mq.cur_x);
            let y0 = mq.start_y.min(mq.cur_y);
            let w = (mq.cur_x - mq.start_x).abs();
            let h = (mq.cur_y - mq.start_y).abs();
            let mr = Rect::new(x0, y0, w, h);
            gfx.fill_rect(mr, pal.selection_fill);
            gfx.stroke_rect(mr, pal.border_focus, 1.0);
        }
    }

    if has_batch_hud {
        let hud_r = Rect::new(content_rect.x, view_rect.y + view_rect.h, content_rect.w, hud_h);
        draw_batch_rename_hud(app, gfx, hud_r, pal);
    }

    gfx.pop_clip();

    if app.dual_pane && show_close {
        let close_r = Rect::new(outer.x + outer.w - 26.0, outer.y + 5.0, 20.0, 20.0);
        let close_hov = ui_hovered(app, close_r);
        gfx.fill_rounded_rect(close_r, 5.0, if close_hov { pal.bg_selected } else { pal.bg_toolbar.with_alpha(0.9) });
        gfx.stroke_rounded_rect(close_r, 5.0, pal.border_subtle, 0.8);
        gfx.draw_text(
            theme::icons::CLOSE,
            close_r,
            FontKey::Icon10,
            if close_hov { pal.text_primary } else { pal.text_muted },
            TextAlign::Center,
        );
        push_hit(app, close_r, HitAction::SplitPaneClose(pane_idx), CursorKind::Pointer, Some("Close Pane (Ctrl+Shift+W)"));
    }
}

fn draw_drag_overlays(app: &VelumApp, gfx: &Renderer, layout: &ShellLayout, pal: &Palette) {
    if let Some(ref td) = app.tab_drag {
        if td.active {
            if let Some(side) = app.tab_drop_zone(td.cur_x, td.cur_y) {
                let ws = layout.workspace;
                let preview_w = layout.preview_pane.map(|r| r.w).unwrap_or(0.0);
                let avail_w = (ws.w - preview_w).max(120.0);
                let zone = match side {
                    DropSplitSide::Left => Rect::new(ws.x + 6.0, ws.y + 6.0, avail_w * 0.5 - 10.0, ws.h - 12.0),
                    DropSplitSide::Right => Rect::new(ws.x + avail_w * 0.5 + 4.0, ws.y + 6.0, avail_w * 0.5 - 10.0, ws.h - 12.0),
                    DropSplitSide::Top => Rect::new(ws.x + 6.0, ws.y + 6.0, avail_w - 12.0, ws.h * 0.5 - 10.0),
                    DropSplitSide::Bottom => Rect::new(ws.x + 6.0, ws.y + ws.h * 0.5 + 4.0, avail_w - 12.0, ws.h * 0.5 - 10.0),
                };
                gfx.fill_rounded_rect(zone, 10.0, pal.selection_fill);
                gfx.stroke_rounded_rect(zone, 10.0, pal.border_focus, 1.5);
                let lbl = match side {
                    DropSplitSide::Left | DropSplitSide::Right => "Drop to split vertically",
                    DropSplitSide::Top | DropSplitSide::Bottom => "Drop to split horizontally",
                };
                gfx.draw_text(lbl, zone, FontKey::Ui125Semi, pal.text_primary, TextAlign::Center);
            } else if td.tearoff {
                let lbl = "Open in new window";
                let pw = gfx.measure_text(lbl, FontKey::Ui115) + 34.0;
                let px = (td.cur_x + 14.0).clamp(8.0, (layout.window.w - pw - 8.0).max(8.0));
                let py = (td.cur_y + 14.0).clamp(8.0, (layout.window.h - 36.0).max(8.0));
                let pr = Rect::new(px, py, pw, 26.0);
                let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
                gfx.fill_rounded_rect(Rect::new(pr.x, pr.y + 2.0, pr.w, pr.h), 7.0, pal.shadow.with_alpha(0.32));
                gfx.fill_rounded_rect(pr, 7.0, pal.bg_menu);
                gfx.stroke_rounded_rect(pr, 7.0, accent.with_alpha(0.65), 1.0);
                gfx.draw_text(theme::icons::OPEN_NEW_WINDOW, Rect::new(pr.x + 8.0, pr.y, 14.0, pr.h), FontKey::Icon12, accent, TextAlign::Center);
                gfx.draw_text(lbl, Rect::new(pr.x + 25.0, pr.y, pr.w - 32.0, pr.h), FontKey::Ui115, pal.text_primary, TextAlign::Left);
            }
        }
    }

    let action_pill_spec = |drop: &Option<DropTarget>, accent: Color| -> Option<(String, Color, u8)> {
        match drop {
            Some(DropTarget::Dir { label, is_copy, .. }) => {
                if *is_copy {
                    Some((format!("Copy to {label}"), theme::ACCENT_GREEN, 1))
                } else {
                    Some((format!("Move to {label}"), accent, 0))
                }
            }
            Some(DropTarget::OpenWith { label, .. }) => {
                Some((format!("Open with {label}"), theme::ACCENT_CYAN, 3))
            }
            Some(DropTarget::RecycleBin) => {
                Some(("Move to Recycle Bin".to_string(), theme::ACCENT_RED, 2))
            }
            Some(DropTarget::FtpUpload { loc, .. }) => {
                Some((format!("Upload to {}", loc.host), theme::ACCENT_CYAN, 1))
            }
            Some(DropTarget::FtpDownload { .. }) => {
                Some(("Download from FTP".to_string(), theme::ACCENT_GREEN, 1))
            }
            None => None,
        }
    };
    let draw_action_badge = |pill: Rect, atxt: &str, acol: Color, akind: u8| {
        gfx.fill_rounded_rect(pill, 6.0, pal.bg_menu.with_alpha(0.96));
        gfx.stroke_rounded_rect(pill, 6.0, acol.with_alpha(0.45), 1.0);
        let icx = pill.x + 12.0;
        let icy = pill.y + pill.h * 0.5;
        match akind {
            1 => {
                gfx.draw_round_line(icx - 3.5, icy, icx + 3.5, icy, acol, 1.4);
                gfx.draw_round_line(icx, icy - 3.5, icx, icy + 3.5, acol, 1.4);
            }
            2 => {
                gfx.draw_text(theme::icons::TRASH, Rect::new(pill.x + 5.0, pill.y, 14.0, pill.h), FontKey::Icon10, acol, TextAlign::Center);
            }
            3 => {
                gfx.draw_text(theme::icons::OPEN_WITH, Rect::new(pill.x + 5.0, pill.y, 14.0, pill.h), FontKey::Icon10, acol, TextAlign::Center);
            }
            _ => {
                gfx.draw_round_line(icx - 4.0, icy, icx + 3.0, icy, acol, 1.4);
                gfx.stroke_polyline(&[(icx + 0.5, icy - 3.0), (icx + 3.5, icy), (icx + 0.5, icy + 3.0)], acol, 1.4);
            }
        }
        gfx.draw_text(atxt, Rect::new(pill.x + 22.0, pill.y, (pill.w - 28.0).max(20.0), pill.h), FontKey::Ui115, pal.text_primary, TextAlign::Left);
    };

    if let Some(ref fd) = app.file_drag {
        if fd.active {
            let drop = app.resolve_drop_target(fd.cur_x, fd.cur_y, fd.ctrl_held);
            let count = fd.paths.len();
            let accent = app.settings.selection_accent.swatch_color(pal.is_dark);

            let label_str: String = fd
                .items
                .first()
                .map(|e| e.name.clone())
                .unwrap_or_else(|| {
                    fd.paths
                        .first()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("Item")
                        .to_string()
                });
            let name_w = gfx.measure_text(&label_str, FontKey::Ui12).clamp(44.0, 178.0);
            let cnt_txt = format!("{count}");
            let cnt_w = if count > 1 {
                (gfx.measure_text(&cnt_txt, FontKey::Ui11) + 12.0).max(20.0)
            } else {
                0.0
            };
            let card_w = (10.0 + 22.0 + 8.0 + name_w + 12.0 + if count > 1 { cnt_w + 6.0 } else { 0.0 }).clamp(108.0, 268.0);
            let card_h = 34.0;

            let action_info = action_pill_spec(&drop, accent);
            let (pill_w, pill_h, pill_gap) = if let Some((ref atxt, _, _)) = action_info {
                let pw = (gfx.measure_text(atxt, FontKey::Ui115) + 30.0).clamp(92.0, 268.0);
                (pw, 22.0, 4.0)
            } else {
                (0.0, 0.0, 0.0)
            };

            let stack_off = if count > 2 { 6.0 } else if count > 1 { 3.0 } else { 0.0 };
            let bound_w = card_w.max(pill_w) + stack_off;
            let bound_h = card_h + stack_off + if action_info.is_some() { pill_gap + pill_h } else { 0.0 };
            let gx = (fd.cur_x + 16.0).clamp(8.0, (layout.window.w - bound_w - 8.0).max(8.0));
            let gy = (fd.cur_y + 14.0).clamp(8.0, (layout.window.h - bound_h - 8.0).max(8.0));
            let ghost_alpha = if drop.is_some() { 0.96 } else { 0.88 };

            if count > 2 {
                let back2 = Rect::new(gx + 6.0, gy + 5.0, card_w, card_h);
                gfx.fill_rounded_rect(back2, 8.0, pal.bg_menu.with_alpha(0.70));
                gfx.stroke_rounded_rect(back2, 8.0, pal.border_menu, 1.0);
            }
            if count > 1 {
                let back1 = Rect::new(gx + 3.0, gy + 2.5, card_w, card_h);
                gfx.fill_rounded_rect(back1, 8.0, pal.bg_menu.with_alpha(0.84));
                gfx.stroke_rounded_rect(back1, 8.0, pal.border_menu, 1.0);
            }

            let card = Rect::new(gx, gy, card_w, card_h);
            gfx.fill_rounded_rect(
                Rect::new(card.x, card.y + 2.0, card.w, card.h),
                8.0,
                pal.shadow.with_alpha(if pal.is_dark { 0.42 } else { 0.16 }),
            );
            gfx.fill_rounded_rect(card, 8.0, pal.bg_menu.with_alpha(ghost_alpha));
            gfx.stroke_rounded_rect(
                card,
                8.0,
                if drop.is_some() { pal.border_focus } else { pal.border_menu },
                1.0,
            );

            let icon_box = Rect::new(card.x + 8.0, card.y + (card_h - 22.0) * 0.5, 22.0, 22.0);
            if let Some(entry) = fd.items.first() {
                draw_entry_icon_px(app, gfx, entry, icon_box, 20.0, 48, pal);
            } else {
                gfx.draw_text(theme::icons::FILE, icon_box, FontKey::Icon14, pal.text_secondary, TextAlign::Center);
            }

            let tx = card.x + 36.0;
            let badge_reserve = if count > 1 { cnt_w + 14.0 } else { 10.0 };
            let tw = (card.x + card.w - tx - badge_reserve).max(20.0);
            gfx.draw_text(
                &label_str,
                Rect::new(tx, card.y, tw, card_h),
                FontKey::Ui12,
                if drop.is_some() { pal.text_primary } else { pal.text_secondary },
                TextAlign::Left,
            );

            if count > 1 {
                let br = Rect::new(card.x + card.w - cnt_w - 8.0, card.y + (card_h - 18.0) * 0.5, cnt_w, 18.0);
                gfx.fill_rounded_rect(br, 9.0, accent);
                gfx.draw_text(&cnt_txt, br, FontKey::Ui11, contrast_fg(accent), TextAlign::Center);
            }

            if let Some((ref atxt, acol, akind)) = action_info {
                let py = card.y + card_h + stack_off + pill_gap;
                let pill = Rect::new(gx, py, pill_w, pill_h);
                draw_action_badge(pill, atxt, acol, akind);
            }
        }
    } else if let Some(ref ed) = app.external_drag {
        let drop = app
            .resolve_drop_target_for_paths_with(&ed.paths, None, ed.x, ed.y, ed.ctrl_held, ed.shift_held, false)
            .or_else(|| {
                let pane_idx = app.ole_fallback_pane_idx(ed.x, ed.y)?;
                let p = app.panes.get(pane_idx)?;
                if !p.is_home_view
                    && !p.is_recycle_view
                    && !p.is_network_view
                    && !p.is_cloud_view
                    && !p.is_search_mode
                    && p.ftp.is_none()
                    && p.archive.is_none()
                    && p.active_tag_view.is_none()
                    && p.dir.is_dir()
                    && !crate::app::is_drag_target_forbidden(&ed.paths, &p.dir)
                {
                    let same_vol = ed.paths.iter().all(|s| crate::fs::transfer::same_volume(s, &p.dir));
                    Some(DropTarget::Dir {
                        pane_id: Some(pane_idx),
                        dir: p.dir.clone(),
                        label: super::dir_title(&p.dir),
                        is_copy: ed.ctrl_held || (!ed.shift_held && !same_vol),
                    })
                } else {
                    None
                }
            });
        let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
        if let Some((ref atxt, acol, akind)) = action_pill_spec(&drop, accent) {
            let pw = (gfx.measure_text(atxt, FontKey::Ui115) + 30.0).clamp(96.0, 268.0);
            let px = (ed.x + 16.0).clamp(8.0, (layout.window.w - pw - 8.0).max(8.0));
            let py = (ed.y + 18.0).clamp(8.0, (layout.window.h - 30.0).max(8.0));
            draw_action_badge(Rect::new(px, py, pw, 22.0), atxt, acol, akind);
        }
    }
}

fn draw_list_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let pane_view = app.panes[pane_idx].view_mode;
    if pane_view == ViewMode::List {
        draw_compact_list_pane(app, gfx, rect, pane_idx, pal);
        return;
    }
    let header_h = theme::LIST_HEADER_HEIGHT;
    let row_h = app.settings.row_density.list_row_height();
    let list_icon_side = (18.0 * app.settings.icon_size.scale()).clamp(14.0, (row_h - 6.0).max(16.0));
    let hdr_r = Rect::new(rect.x, rect.y, rect.w, header_h);
    gfx.draw_line(
        hdr_r.x,
        hdr_r.y + hdr_r.h - 0.5,
        hdr_r.x + hdr_r.w,
        hdr_r.y + hdr_r.h - 0.5,
        pal.border_subtle,
        1.0,
    );

    let is_recycle = app.panes[pane_idx].is_recycle_view;
    let is_search = app.panes[pane_idx].is_search_mode;
    let has_git = app.panes[pane_idx].git.is_some();
    let git_mode = app.panes[pane_idx].git_mode && has_git && !is_recycle && !is_search;
    let has_tags = app.show_tags && app.panes[pane_idx].has_any_tags;
    let compare_active = app.panes[pane_idx].compare_active;

    let x_pad = 16.0;
    let dual_close_pad = if app.dual_pane { 24.0 } else { 0.0 };
    let usable = (rect.w - x_pad * 2.0 - 10.0 - dual_close_pad).max(180.0);
    let show_cloud_col = !is_recycle
        && !git_mode
        && (app.cloud_drive_for_path(&app.panes[pane_idx].dir).is_some()
            || app.panes[pane_idx].has_any_cloud_state);
    let w_cloud = if show_cloud_col && usable >= 460.0 { 44.0 } else { 0.0 };

    let (mut w_name, w_tag, w_commit, w_author, w_sha, mut w_mod, w_type, mut w_size) = if git_mode {
        if usable >= 680.0 {
            (usable * 0.24, 0.0, usable * 0.34, usable * 0.15, usable * 0.12, 0.0, 0.0, usable * 0.15)
        } else if usable >= 460.0 {
            (usable * 0.28, 0.0, usable * 0.38, usable * 0.18, usable * 0.16, 0.0, 0.0, 0.0)
        } else {
            (usable * 0.45, 0.0, usable * 0.55, 0.0, 0.0, 0.0, 0.0, 0.0)
        }
    } else {
        let w_tag_v = if has_tags && usable >= 460.0 { (usable * 0.13).clamp(72.0, 120.0) } else { 0.0 };
        let w_commit_v = if (is_recycle || is_search) && usable >= 460.0 { (usable * 0.26).clamp(110.0, 260.0) } else { 0.0 };
        let avail_cols = (usable - w_tag_v - w_commit_v - w_cloud).max(140.0);
        let (wn, wm, wt, ws) = app.list_effective_col_widths(avail_cols);
        (wn, w_tag_v, w_commit_v, 0.0, 0.0, wm, wt, ws)
    };
    if !git_mode && !app.show_file_sizes && w_size > 0.0 {
        w_name += w_size;
        w_size = 0.0;
    }
    if git_mode && w_cloud > 0.0 && w_name > 120.0 {
        w_name = (w_name - w_cloud).max(60.0);
    }

    let mut hx = rect.x + x_pad;
    let sort_by = app.panes[pane_idx].sort_by;
    let sort_asc = app.panes[pane_idx].sort_asc;

    let draw_hdr = |app: &mut VelumApp, label: &str, w: f32, col_sort: Option<SortBy>, resize_kind: Option<ListColResizeKind>, align: TextAlign, x: &mut f32| {
        if w <= 0.0 {
            return;
        }
        let r = Rect::new(*x, hdr_r.y, w, hdr_r.h);
        let suffix = match col_sort {
            Some(s) if s == sort_by => if sort_asc { " ↑" } else { " ↓" },
            _ => "",
        };
        if suffix.is_empty() {
            gfx.draw_text(label, r, FontKey::Ui11, pal.text_dim, align);
        } else {
            gfx.draw_text(&format!("{label}{suffix}"), r, FontKey::Ui11, pal.text_dim, align);
        }
        if let Some(s) = col_sort {
            push_hit(app, r, HitAction::SortColumnHeader(s), CursorKind::Pointer, None);
        }
        *x += w;
        if let Some(rk) = resize_kind {
            let div_r = Rect::new(*x - 4.0, hdr_r.y, 8.0, hdr_r.h);
            let dhov = ui_hovered(app, div_r);
            gfx.draw_line(
                *x,
                hdr_r.y + 6.0,
                *x,
                hdr_r.y + hdr_r.h - 6.0,
                if dhov { pal.border_focus } else { pal.border_row },
                if dhov { 1.5 } else { 1.0 },
            );
            push_hit(app, div_r, HitAction::ColHeaderResizeStart(rk), CursorKind::ResizeEW, Some("Drag to resize column"));
        }
    };

    draw_hdr(app, "Name", w_name, Some(SortBy::Name), if !git_mode { Some(ListColResizeKind::Name) } else { None }, TextAlign::Left, &mut hx);
    if w_tag > 0.0 {
        draw_hdr(app, "Tag", w_tag, None, None, TextAlign::Left, &mut hx);
    }
    if git_mode {
        draw_hdr(app, "Message", w_commit, None, None, TextAlign::Left, &mut hx);
        draw_hdr(app, "Author", w_author, None, None, TextAlign::Left, &mut hx);
        draw_hdr(app, "Commit SHA", w_sha, None, None, TextAlign::Left, &mut hx);
    } else if w_commit > 0.0 {
        let mid_hdr = if is_recycle {
            "Original location"
        } else if is_search {
            "Location"
        } else {
            "Last commit"
        };
        draw_hdr(app, mid_hdr, w_commit, None, None, TextAlign::Left, &mut hx);
    }
    if w_mod > 0.0 {
        let mod_hdr = if app.panes[pane_idx].is_recycle_view { "Date deleted" } else { "Date modified" };
        draw_hdr(app, mod_hdr, w_mod, Some(SortBy::Modified), if !git_mode { Some(ListColResizeKind::Modified) } else { None }, TextAlign::Left, &mut hx);
    }
    draw_hdr(app, "Type", w_type, Some(SortBy::Type), if !git_mode && w_type > 0.0 { Some(ListColResizeKind::Type) } else { None }, TextAlign::Left, &mut hx);
    if w_cloud > 0.0 {
        draw_hdr(app, "Status", w_cloud, None, None, TextAlign::Center, &mut hx);
    }
    draw_hdr(
        app,
        if git_mode { "Updated" } else { "Size" },
        w_size,
        Some(if git_mode { SortBy::Modified } else { SortBy::Size }),
        if !git_mode && w_size > 0.0 { Some(ListColResizeKind::Size) } else { None },
        TextAlign::Right,
        &mut hx,
    );
    let _ = &mut w_mod;

    let body = Rect::new(rect.x, rect.y + header_h, rect.w, (rect.h - header_h).max(0.0));
    let total_items = app.panes[pane_idx].visible_entries.len();

    if total_items == 0 {
        draw_pane_empty_state(app, gfx, body, pane_idx, pal);
        return;
    }

    let use_date_groups = app.panes[pane_idx].group_by == GroupBy::Date
        && !app.panes[pane_idx].is_search_mode
        && matches!(pane_view, ViewMode::List | ViewMode::Details)
        && app.panes[pane_idx].date_groups.last().map(|&(_, _, e)| e) == Some(total_items);
    let grp_hdr_h = 28.0f32;

    enum ListDisplayRow {
        Header { group: DateGroup, collapsed: bool, y: f32 },
        Entry { idx: usize, y: f32 },
    }

    let content_h: f32 = if use_date_groups {
        let pane = &app.panes[pane_idx];
        let mut y_acc = 6.0f32;
        for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
            if gi > 0 {
                y_acc += 6.0;
            }
            y_acc += grp_hdr_h;
            if !pane.collapsed_groups.contains(&g) {
                y_acc += (end - start) as f32 * row_h;
            }
        }
        y_acc
    } else {
        total_items as f32 * row_h
    };

    let max_scroll = (content_h - body.h).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_y = app.panes[pane_idx].scroll_y;

    let visible_iter: Vec<ListDisplayRow> = if use_date_groups {
        let pane = &app.panes[pane_idx];
        let vis_end = scroll_y + body.h + row_h;
        let mut out = Vec::with_capacity(((body.h / row_h).ceil() as usize) + 8);
        let mut y_acc = 6.0f32;
        for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
            if gi > 0 {
                y_acc += 6.0;
            }
            let collapsed = pane.collapsed_groups.contains(&g);
            if y_acc + grp_hdr_h >= scroll_y && y_acc <= vis_end {
                out.push(ListDisplayRow::Header { group: g, collapsed, y: y_acc });
            }
            y_acc += grp_hdr_h;
            if !collapsed {
                let count = end - start;
                let sec_h = count as f32 * row_h;
                if y_acc + sec_h >= scroll_y && y_acc <= vis_end {
                    let first_rel = ((scroll_y - y_acc) / row_h).floor().max(0.0) as usize;
                    let last_rel = (((vis_end - y_acc) / row_h).ceil().max(0.0) as usize).min(count);
                    for rel in first_rel..last_rel {
                        out.push(ListDisplayRow::Entry { idx: start + rel, y: y_acc + rel as f32 * row_h });
                    }
                }
                y_acc += sec_h;
            }
            if y_acc > vis_end {
                break;
            }
        }
        out
    } else {
        let first_idx = ((scroll_y / row_h).floor() as usize).min(total_items);
        let visible_count = ((body.h / row_h).ceil() as usize) + 2;
        let last_idx = (first_idx + visible_count).min(total_items);
        (first_idx..last_idx)
            .map(|idx| ListDisplayRow::Entry { idx, y: idx as f32 * row_h })
            .collect()
    };

    gfx.push_clip(body);
    let entries = std::mem::take(&mut app.panes[pane_idx].visible_entries);
    let mut inline_rename = app.inline_rename.take();
    for disp in visible_iter {
        let (idx, y) = match disp {
            ListDisplayRow::Header { group, collapsed, y } => {
                draw_date_group_header(app, gfx, body, x_pad, body.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                continue;
            }
            ListDisplayRow::Entry { idx, y } => (idx, body.y + y - scroll_y),
        };
        let row_r = Rect::new(body.x + 8.0, y + 1.0, body.w - 16.0, row_h - 2.0);
        let entry = &entries[idx];
        ensure_icon_for_entry(app, entry, false);
        if entry.is_dir && !is_search {
            app.queue_missing_folder_size(entry);
        }

        let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
        let is_hov = ui_hovered(app, row_r);
        let is_press = ui_pressed(app, row_r);
        let drag_active = active_drag_info(app).is_some();
        let is_drop_dir = is_drag_drop_target(app, row_r, &entry.path, entry.is_dir);

        if is_drop_dir {
            gfx.fill_rounded_rect(row_r, 6.0, pal.selection_fill);
            gfx.stroke_rounded_rect(row_r, 6.0, pal.border_focus, 1.2);
        } else if is_sel {
            gfx.fill_rounded_rect(row_r, 6.0, pal.bg_selected);
        } else if is_press && !drag_active {
            gfx.fill_rounded_rect(row_r, 6.0, pal.bg_pressed);
        } else if is_hov && !drag_active {
            gfx.fill_rounded_rect(row_r, 6.0, pal.bg_hover);
        }
        gfx.draw_line(
            body.x + 16.0,
            y + row_h - 0.5,
            body.x + body.w - 16.0,
            y + row_h - 0.5,
            pal.border_row,
            1.0,
        );

        let cut_a = entry_cut_alpha(app, &entry.path);
        let mut cx = body.x + x_pad;
        let icon_r = Rect::new(cx, row_r.y, list_icon_side + 2.0, row_r.h);
        draw_entry_icon(app, gfx, entry, icon_r, list_icon_side, pal);

        let git_badge = if git_mode {
            git_state_for_entry(&app.panes[pane_idx], entry)
        } else {
            None
        };
        let compare_mark = if compare_active {
            app.panes[pane_idx].compare_status.get(&entry.path).copied()
        } else {
            None
        };
        let cmp_badge_w = match compare_mark {
            Some(_) => 54.0,
            None => 0.0,
        };
        let badge_w = if git_badge.is_some() { 18.0 } else { 0.0 };
        let name_r = Rect::new(cx + 10.0 + list_icon_side, row_r.y, (w_name - 18.0 - list_icon_side - badge_w - cmp_badge_w).max(30.0), row_r.h);

        let renaming_here = inline_rename
            .as_ref()
            .map(|ir| ir.pane_id == pane_idx && ir.path == entry.path)
            .unwrap_or(false);
        if renaming_here {
            let box_r = Rect::new(name_r.x - 4.0, row_r.y + 3.0, name_r.w + 8.0, row_r.h - 6.0);
            if let Some(ref mut ir) = inline_rename {
                draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui13, ir, pal);
            }
        } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
            draw_inline_batch_preview(gfx, name_r, FontKey::Ui13, &prev, false, pal);
        } else {
            let label = display_entry_name(entry, app.show_extensions, false);
            let search_q = app.search_input.text.trim();
            let name_col = dim_entry_color(if is_sel { pal.text_primary } else { pal.text_body }, cut_a);
            if is_search && !search_q.is_empty() {
                draw_text_highlighted(
                    gfx,
                    label,
                    search_q,
                    name_r,
                    FontKey::Ui13,
                    name_col,
                    TextAlign::Left,
                    app.settings.selection_accent.swatch_color(pal.is_dark),
                    pal.is_dark,
                );
            } else {
                gfx.draw_text(
                    label,
                    name_r,
                    FontKey::Ui13,
                    name_col,
                    TextAlign::Left,
                );
            }
        }

        if let Some(mark) = compare_mark {
            let (mlbl, mcol) = match mark {
                CompareMark::Unique => ("Unique", theme::ACCENT_CYAN),
                CompareMark::Newer => ("Newer", theme::ACCENT_GREEN),
                CompareMark::Older => ("Older", theme::ACCENT_AMBER),
            };
            let mw = 48.0;
            let mx = (cx + w_name - mw - badge_w - 6.0).max(name_r.x + 24.0);
            let mr = Rect::new(mx, row_r.y + (row_r.h - 17.0) * 0.5, mw, 17.0);
            gfx.fill_rounded_rect(mr, 4.0, dim_entry_color(mcol.with_alpha(0.16), cut_a));
            gfx.draw_text(mlbl, mr, FontKey::Ui105Semi, dim_entry_color(mcol, cut_a), TextAlign::Center);
        }
        let mut git_badge_hit: Option<(Rect, PathBuf, &'static str)> = None;
        if let Some(st) = git_badge {
            let br = Rect::new((cx + w_name - 24.0).max(name_r.x + 24.0), row_r.y, 16.0, row_r.h);
            let pill = Rect::new(br.x - 1.0, row_r.y + (row_r.h - 18.0) * 0.5, 18.0, 18.0);
            let (badge_col, badge_tip) = git_badge_spec(&app.panes[pane_idx], entry, st);
            if git_mode && ui_hovered(app, pill) {
                gfx.fill_rounded_rect(pill, 4.0, pal.bg_hover);
            }
            gfx.draw_text(st.short_badge(), br, FontKey::Mono11, dim_entry_color(badge_col, cut_a), TextAlign::Center);
            if git_mode {
                git_badge_hit = Some((pill, entry.path.clone(), badge_tip));
            }
        }
        cx += w_name;

        if w_tag > 0.0 {
            if let Some(tag) = entry.tag {
                let tag_r = Rect::new(cx, row_r.y, w_tag - 8.0, row_r.h);
                let dot_r = Rect::new(cx, row_r.y + (row_r.h - 8.0) * 0.5, 8.0, 8.0);
                gfx.fill_rounded_rect(dot_r, 4.0, dim_entry_color(tag.color(), cut_a));
                gfx.draw_text(tag.name(), Rect::new(cx + 14.0, row_r.y, tag_r.w - 14.0, row_r.h), FontKey::Ui115, dim_entry_color(pal.text_secondary, cut_a), TextAlign::Left);
            }
            cx += w_tag;
        }

        if git_mode {
            if let Some(meta) = app.panes[pane_idx].git.as_ref().and_then(|g| g.commits.get(&entry.path)) {
                gfx.draw_text(
                    &meta.message,
                    Rect::new(cx, row_r.y, (w_commit - 12.0).max(20.0), row_r.h),
                    FontKey::Ui12,
                    dim_entry_color(pal.text_body, cut_a),
                    TextAlign::Left,
                );
                if w_author > 0.0 {
                    gfx.draw_text(
                        &meta.author,
                        Rect::new(cx + w_commit, row_r.y, (w_author - 10.0).max(20.0), row_r.h),
                        FontKey::Ui12,
                        dim_entry_color(pal.text_muted, cut_a),
                        TextAlign::Left,
                    );
                }
                if w_sha > 0.0 {
                    gfx.draw_text(
                        &meta.sha,
                        Rect::new(cx + w_commit + w_author, row_r.y, (w_sha - 8.0).max(20.0), row_r.h),
                        FontKey::Mono11,
                        dim_entry_color(pal.text_muted, cut_a),
                        TextAlign::Left,
                    );
                }
            }
            cx += w_commit + w_author + w_sha;
        } else if w_commit > 0.0 {
            if is_recycle || is_search {
                let loc_cow = if is_search {
                    entry
                        .path
                        .parent()
                        .map(|p| p.to_string_lossy())
                        .unwrap_or_else(|| std::borrow::Cow::Borrowed(entry.display_rel.as_str()))
                } else {
                    std::borrow::Cow::Borrowed(entry.display_rel.as_str())
                };
                gfx.draw_text(
                    &loc_cow,
                    Rect::new(cx, row_r.y, (w_commit - 8.0).max(20.0), row_r.h),
                    FontKey::Ui12,
                    dim_entry_color(pal.text_muted, cut_a),
                    TextAlign::Left,
                );
            } else if let Some(meta) = app.panes[pane_idx].git.as_ref().and_then(|g| g.commits.get(&entry.path)) {
                let sha_r = Rect::new(cx, row_r.y, 58.0, row_r.h);
                gfx.draw_text(&meta.sha, sha_r, FontKey::Mono11, dim_entry_color(pal.text_muted, cut_a), TextAlign::Left);
                let msg_r = Rect::new(cx + 60.0, row_r.y, (w_commit - 68.0).max(20.0), row_r.h);
                gfx.draw_text(
                    &format!("{} · {}", meta.message, meta.author),
                    msg_r,
                    FontKey::Ui115,
                    dim_entry_color(pal.text_muted, cut_a),
                    TextAlign::Left,
                );
            }
            cx += w_commit;
        }

        if w_mod > 0.0 {
            let mod_lbl = display_modified_label(entry, app.settings.date_format);
            gfx.draw_text(&mod_lbl, Rect::new(cx, row_r.y, w_mod - 8.0, row_r.h), FontKey::Ui12, dim_entry_color(pal.text_muted, cut_a), TextAlign::Left);
            cx += w_mod;
        }

        if w_type > 0.0 {
            let kind_lbl = if entry.is_dir { "Folder" } else if !entry.ext.is_empty() { &entry.ext } else { entry.kind.label() };
            gfx.draw_text(kind_lbl, Rect::new(cx, row_r.y, w_type - 8.0, row_r.h), FontKey::Ui12, dim_entry_color(pal.text_muted, cut_a), TextAlign::Left);
            cx += w_type;
        }

        if w_cloud > 0.0 {
            let sr = Rect::new(cx, row_r.y, w_cloud, row_r.h);
            match entry.cloud_state {
                crate::fs::CloudSyncState::OnlineOnly => {
                    gfx.draw_text(theme::icons::CLOUD, sr, FontKey::Icon12, dim_entry_color(pal.text_muted, cut_a), TextAlign::Center);
                }
                crate::fs::CloudSyncState::AlwaysLocal => {
                    gfx.draw_text(theme::icons::CHECK, sr, FontKey::Icon12, dim_entry_color(theme::ACCENT_GREEN, cut_a), TextAlign::Center);
                }
                crate::fs::CloudSyncState::LocallyAvailable => {
                    gfx.draw_text(theme::icons::CHECK, sr, FontKey::Icon12, dim_entry_color(pal.text_dim, cut_a), TextAlign::Center);
                }
                crate::fs::CloudSyncState::None => {}
            }
            cx += w_cloud;
        }

        if w_size > 0.0 {
            let size_str: String = if git_mode {
                app.panes[pane_idx]
                    .git
                    .as_ref()
                    .and_then(|g| g.commits.get(&entry.path))
                    .map(|m| if m.rel_time.is_empty() { entry.modified_label.clone() } else { m.rel_time.clone() })
                    .unwrap_or_else(|| entry.modified_label.clone())
            } else if entry.is_dir {
                if app.show_folder_sizes {
                    match app.folder_sizes.get(&entry.path) {
                        Some(&(bytes, approx)) => {
                            let fmt = format_size(bytes);
                            if approx { format!("{fmt}+") } else { fmt }
                        }
                        None => "—".to_string(),
                    }
                } else {
                    String::new()
                }
            } else {
                entry.size_label.clone()
            };
            gfx.draw_text(&size_str, Rect::new(cx, row_r.y, w_size, row_r.h), FontKey::Ui12, dim_entry_color(pal.text_muted, cut_a), TextAlign::Right);
        }

        let push_row_clipped = row_r.y + row_r.h > body.y && row_r.y < body.y + body.h;
        if push_row_clipped {
            let cy0 = row_r.y.max(body.y);
            let cy1 = (row_r.y + row_r.h).min(body.y + body.h);
            let clipped_r = Rect::new(row_r.x, cy0, row_r.w, (cy1 - cy0).max(0.0));
            push_hit(app, clipped_r, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
            if let Some((pill_r, bp, tip)) = git_badge_hit {
                if !drag_active {
                    let by0 = pill_r.y.max(body.y);
                    let by1 = (pill_r.y + pill_r.h).min(body.y + body.h);
                    if by1 > by0 {
                        push_hit(
                            app,
                            Rect::new(pill_r.x, by0, pill_r.w, by1 - by0),
                            HitAction::GitToggleStagePath(bp),
                            CursorKind::Pointer,
                            Some(tip),
                        );
                    }
                }
            }
        }
    }
    app.panes[pane_idx].visible_entries = entries;
    app.inline_rename = inline_rename;
    gfx.pop_clip();

    if active_drag_info(app).is_none() {
        draw_scrollbar_interactive(app, gfx, body, content_h, scroll_y, Some(ScrollTarget::PaneVertical(pane_idx)), pal);
    }
}

fn draw_compact_list_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let total_items = app.panes[pane_idx].visible_entries.len();
    if total_items == 0 {
        draw_pane_empty_state(app, gfx, rect, pane_idx, pal);
        return;
    }

    let row_h = (app.settings.row_density.list_row_height() - 5.0).clamp(24.0, 32.0);
    let icon_side = (16.0 * app.settings.icon_size.scale()).clamp(14.0, (row_h - 6.0).max(16.0));
    let pad_x = 10.0;
    let pad_y = 6.0;
    let has_scroll_reserve = 12.0;
    let avail_h = (rect.h - pad_y * 2.0 - has_scroll_reserve).max(row_h);
    let rows_per_col = ((avail_h / row_h).floor() as usize).max(1);
    let col_count = (total_items + rows_per_col - 1) / rows_per_col;
    let col_w = 232.0_f32.min((rect.w - pad_x * 2.0).max(160.0));
    let content_w = pad_x * 2.0 + col_count as f32 * col_w;
    let max_scroll = (content_w - rect.w).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_x = app.panes[pane_idx].scroll_y;
    let is_search = app.panes[pane_idx].is_search_mode;
    let compare_active = app.panes[pane_idx].compare_active;
    let has_git = app.panes[pane_idx].git.is_some();
    let git_mode = app.panes[pane_idx].git_mode && has_git && !app.panes[pane_idx].is_recycle_view && !is_search;

    gfx.push_clip(rect);
    let entries = std::mem::take(&mut app.panes[pane_idx].visible_entries);
    let mut inline_rename = app.inline_rename.take();
    let first_col = ((scroll_x - pad_x).max(0.0) / col_w).floor() as usize;
    let vis_cols = ((rect.w / col_w).ceil() as usize) + 2;
    let last_col = (first_col + vis_cols).min(col_count);

    for col in first_col..last_col {
        let col_x = rect.x + pad_x + col as f32 * col_w - scroll_x;
        let start = col * rows_per_col;
        let end = (start + rows_per_col).min(total_items);
        if col > 0 {
            gfx.draw_line(
                col_x - 3.0,
                rect.y + pad_y,
                col_x - 3.0,
                rect.y + pad_y + rows_per_col as f32 * row_h,
                pal.border_row,
                1.0,
            );
        }
        for idx in start..end {
            let row = idx - start;
            let ry = rect.y + pad_y + row as f32 * row_h;
            let item_r = Rect::new(col_x, ry + 1.0, col_w - 8.0, row_h - 2.0);
            let entry = &entries[idx];
            ensure_icon_for_entry(app, entry, false);

            let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
            let is_hov = ui_hovered(app, item_r);
            let is_press = ui_pressed(app, item_r);
            let drag_active = active_drag_info(app).is_some();
            let is_drop_dir = is_drag_drop_target(app, item_r, &entry.path, entry.is_dir);

            if is_drop_dir {
                gfx.fill_rounded_rect(item_r, 5.0, pal.selection_fill);
                gfx.stroke_rounded_rect(item_r, 5.0, pal.border_focus, 1.2);
            } else if is_sel {
                gfx.fill_rounded_rect(item_r, 5.0, pal.bg_selected);
            } else if is_press && !drag_active {
                gfx.fill_rounded_rect(item_r, 5.0, pal.bg_pressed);
            } else if is_hov && !drag_active {
                gfx.fill_rounded_rect(item_r, 5.0, pal.bg_hover);
            }

            let cut_a = entry_cut_alpha(app, &entry.path);
            let icon_r = Rect::new(item_r.x + 6.0, item_r.y, icon_side + 2.0, item_r.h);
            draw_entry_icon(app, gfx, entry, icon_r, icon_side, pal);

            let cmp_mark = if compare_active {
                app.panes[pane_idx].compare_status.get(&entry.path).copied()
            } else {
                None
            };
            let git_badge = if git_mode {
                git_state_for_entry(&app.panes[pane_idx], entry)
            } else {
                None
            };
            let right_reserve = if cmp_mark.is_some() { 14.0 } else { 0.0 } + if git_badge.is_some() { 16.0 } else { 0.0 };
            let name_r = Rect::new(
                icon_r.x + icon_side + 6.0,
                item_r.y,
                (item_r.w - icon_side - 18.0 - right_reserve).max(24.0),
                item_r.h,
            );

            let renaming_here = inline_rename
                .as_ref()
                .map(|ir| ir.pane_id == pane_idx && ir.path == entry.path)
                .unwrap_or(false);
            if renaming_here {
                let box_r = Rect::new(name_r.x - 3.0, item_r.y + 2.0, name_r.w + 6.0, item_r.h - 4.0);
                if let Some(ref mut ir) = inline_rename {
                    draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui125, ir, pal);
                }
            } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
                draw_inline_batch_preview(gfx, name_r, FontKey::Ui125, &prev, false, pal);
            } else {
                let label = display_entry_name(entry, app.show_extensions, false);
                let search_q = app.search_input.text.trim();
                let name_col = dim_entry_color(if is_sel { pal.text_primary } else { pal.text_body }, cut_a);
                if is_search && !search_q.is_empty() {
                    draw_text_highlighted(
                        gfx,
                        label,
                        search_q,
                        name_r,
                        FontKey::Ui125,
                        name_col,
                        TextAlign::Left,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(label, name_r, FontKey::Ui125, name_col, TextAlign::Left);
                }
            }

            if let Some(mark) = cmp_mark {
                let dot_col = match mark {
                    CompareMark::Unique => theme::ACCENT_CYAN,
                    CompareMark::Newer => theme::ACCENT_GREEN,
                    CompareMark::Older => theme::ACCENT_AMBER,
                };
                gfx.fill_rounded_rect(
                    Rect::new(item_r.x + item_r.w - right_reserve - 2.0, item_r.y + (item_r.h - 7.0) * 0.5, 7.0, 7.0),
                    3.5,
                    dim_entry_color(dot_col, cut_a),
                );
            }
            if let Some(st) = git_badge {
                let (badge_col, _) = git_badge_spec(&app.panes[pane_idx], entry, st);
                gfx.draw_text(
                    st.short_badge(),
                    Rect::new(item_r.x + item_r.w - 18.0, item_r.y, 14.0, item_r.h),
                    FontKey::Mono11,
                    dim_entry_color(badge_col, cut_a),
                    TextAlign::Center,
                );
            }

            let cx0 = item_r.x.max(rect.x);
            let cx1 = (item_r.x + item_r.w).min(rect.x + rect.w);
            if cx1 > cx0 {
                push_hit(
                    app,
                    Rect::new(cx0, item_r.y, cx1 - cx0, item_r.h),
                    HitAction::FileRow { pane_id: pane_idx, idx },
                    CursorKind::Pointer,
                    None,
                );
            }
        }
    }

    app.panes[pane_idx].visible_entries = entries;
    app.inline_rename = inline_rename;
    gfx.pop_clip();

    if active_drag_info(app).is_none() {
        draw_hscrollbar_interactive(app, gfx, rect, content_w, scroll_x, ScrollTarget::PaneVertical(pane_idx), pal);
    }
}

fn draw_pane_empty_state(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    if app.panes[pane_idx].is_network_view && !app.panes[pane_idx].loading {
        draw_network_empty_state(app, gfx, rect, pane_idx, pal);
        return;
    }
    let pane = &app.panes[pane_idx];
    let (msg, hint): (&str, Option<&str>) = if pane.loading {
        if pane.ftp.is_some() {
            ("Connecting to FTP server...", None)
        } else if pane.is_search_mode {
            (if pane.is_home_view { "Searching This PC..." } else { "Searching..." }, None)
        } else {
            ("Loading...", None)
        }
    } else if pane.is_recycle_view {
        ("Recycle Bin is empty", Some("Deleted files appear here until permanently removed"))
    } else if pane.is_search_mode {
        ("No matching items found", Some("Try a different name, wildcard, or regex search"))
    } else if pane.active_tag_view.is_some() {
        ("No items with this tag", Some("Right-click any file or folder to assign tags"))
    } else if pane.archive.is_some() {
        ("Archive folder is empty", None)
    } else if pane.ftp.is_some() {
        ("Remote folder is empty", Some("Drag files here to upload"))
    } else {
        ("This folder is empty", Some("Press Ctrl+Shift+N to create a folder or drag files here"))
    };
    if let Some(sub) = hint.filter(|_| rect.h >= 64.0 && rect.w >= 140.0) {
        let cy = rect.y + (rect.h - 38.0) * 0.5;
        let text_w = (rect.w - 24.0).max(0.0);
        gfx.draw_text(msg, Rect::new(rect.x + 12.0, cy, text_w, 20.0), FontKey::Ui13, pal.text_dim, TextAlign::Center);
        gfx.draw_text(sub, Rect::new(rect.x + 12.0, cy + 21.0, text_w, 17.0), FontKey::Ui115, pal.text_muted, TextAlign::Center);
    } else {
        gfx.draw_text(msg, rect, FontKey::Ui13, pal.text_dim, TextAlign::Center);
    }
}

fn draw_grid_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let entries_len = app.panes[pane_idx].visible_entries.len();
    if entries_len == 0 {
        draw_pane_empty_state(app, gfx, rect, pane_idx, pal);
        return;
    }

    let view_mode = app.panes[pane_idx].view_mode;
    let is_search = app.panes[pane_idx].is_search_mode;
    let icon_px = view_mode.icon_px();
    let sc = app.settings.icon_size.scale();
    let (min_w, cell_h, icon_side, gap) = match view_mode {
        ViewMode::ExtraLargeIcons => (168.0 * sc.max(0.95), 118.0 + 42.0 * sc, (88.0 * sc).clamp(64.0, 112.0), 14.0),
        ViewMode::LargeIcons => (142.0 * sc.max(0.94), 94.0 + 36.0 * sc, (60.0 * sc).clamp(46.0, 82.0), 12.0),
        ViewMode::SmallIcons => (190.0, (34.0 * sc.max(0.92)).max(30.0), (18.0 * sc).clamp(14.0, 24.0), 6.0),
        ViewMode::Tiles => (240.0 * sc.max(0.95), (62.0 + 8.0 * (sc - 1.0)).max(56.0), (40.0 * sc).clamp(32.0, 50.0), 10.0),
        _ => (126.0 * sc.max(0.94), 78.0 + 32.0 * sc, (42.0 * sc).clamp(32.0, 58.0), 12.0),
    };

    let pad = 18.0;
    let usable_w = (rect.w - pad * 2.0 - 8.0).max(min_w);
    let cols = ((usable_w + gap) / (min_w + gap)).floor().max(1.0) as usize;
    let cell_w = (usable_w - gap * (cols - 1) as f32) / cols as f32;
    let stride_y = cell_h + gap;
    let use_date_groups = app.panes[pane_idx].group_by == GroupBy::Date
        && !is_search
        && app.panes[pane_idx].date_groups.last().map(|&(_, _, e)| e) == Some(entries_len);
    let grp_hdr_h = 28.0_f32;

    enum GridDisplayItem {
        Header { group: DateGroup, collapsed: bool, y: f32 },
        Card { idx: usize, col: usize, y: f32 },
    }

    let content_h: f32 = if use_date_groups {
        let pane = &app.panes[pane_idx];
        let mut y_acc = 6.0_f32;
        for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
            if gi > 0 {
                y_acc += 8.0;
            }
            y_acc += grp_hdr_h + 4.0;
            if !pane.collapsed_groups.contains(&g) {
                let count = end - start;
                if count > 0 {
                    let grp_rows = (count + cols - 1) / cols;
                    y_acc += grp_rows as f32 * cell_h + (grp_rows.saturating_sub(1)) as f32 * gap;
                }
            }
        }
        y_acc + pad
    } else {
        let rows = (entries_len + cols - 1) / cols;
        pad * 2.0 + rows as f32 * cell_h + (rows.saturating_sub(1)) as f32 * gap
    };

    let max_scroll = (content_h - rect.h).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_y = app.panes[pane_idx].scroll_y;

    let visible_grid: Vec<GridDisplayItem> = if use_date_groups {
        let pane = &app.panes[pane_idx];
        let vis_end = scroll_y + rect.h + cell_h;
        let mut out = Vec::with_capacity(cols * (((rect.h / stride_y).ceil() as usize) + 3));
        let mut y_acc = 6.0_f32;
        for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
            if gi > 0 {
                y_acc += 8.0;
            }
            let collapsed = pane.collapsed_groups.contains(&g);
            if y_acc + grp_hdr_h >= scroll_y && y_acc <= vis_end {
                out.push(GridDisplayItem::Header { group: g, collapsed, y: y_acc });
            }
            y_acc += grp_hdr_h + 4.0;
            if !collapsed {
                let count = end - start;
                if count > 0 {
                    let grp_rows = (count + cols - 1) / cols;
                    let sec_h = grp_rows as f32 * cell_h + (grp_rows.saturating_sub(1)) as f32 * gap;
                    if y_acc + sec_h >= scroll_y && y_acc <= vis_end {
                        let first_row = ((scroll_y - y_acc) / stride_y).floor().max(0.0) as usize;
                        let last_row = (((vis_end - y_acc) / stride_y).ceil().max(0.0) as usize).min(grp_rows);
                        for r in first_row..last_row {
                            let row_start = r * cols;
                            let row_end = (row_start + cols).min(count);
                            for local_i in row_start..row_end {
                                out.push(GridDisplayItem::Card {
                                    idx: start + local_i,
                                    col: local_i - row_start,
                                    y: y_acc + r as f32 * stride_y,
                                });
                            }
                        }
                    }
                    y_acc += sec_h;
                }
            }
            if y_acc > vis_end {
                break;
            }
        }
        out
    } else {
        let rows = (entries_len + cols - 1) / cols;
        let first_row = (((scroll_y - pad).max(0.0)) / stride_y).floor() as usize;
        let last_row = (((scroll_y + rect.h) / stride_y).ceil() as usize + 1).min(rows);
        let mut out = Vec::new();
        for r in first_row..last_row {
            for c in 0..cols {
                let idx = r * cols + c;
                if idx >= entries_len {
                    break;
                }
                out.push(GridDisplayItem::Card {
                    idx,
                    col: c,
                    y: pad + r as f32 * stride_y,
                });
            }
        }
        out
    };

    gfx.push_clip(rect);
    let entries = std::mem::take(&mut app.panes[pane_idx].visible_entries);
    let mut inline_rename = app.inline_rename.take();
    for disp in visible_grid {
        let (idx, c, y_off) = match disp {
            GridDisplayItem::Header { group, collapsed, y } => {
                draw_date_group_header(app, gfx, rect, pad, rect.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                continue;
            }
            GridDisplayItem::Card { idx, col, y } => (idx, col, y),
        };
        let x = rect.x + pad + c as f32 * (cell_w + gap);
        let y = rect.y + y_off - scroll_y;
        let card = Rect::new(x, y, cell_w, cell_h);
        let entry = &entries[idx];
        ensure_icon_for_entry_px(app, entry, icon_px);
        if entry.is_dir && !is_search {
            app.queue_missing_folder_size(entry);
        }

        let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
        let is_hov = ui_hovered(app, card);
        let is_press = ui_pressed(app, card);
        let drag_active = active_drag_info(app).is_some();
        let is_drop_dir = is_drag_drop_target(app, card, &entry.path, entry.is_dir);

        if is_drop_dir {
            gfx.fill_rounded_rect(card, 8.0, pal.selection_fill);
            gfx.stroke_rounded_rect(card, 8.0, pal.border_focus, 1.4);
        } else if is_sel {
            gfx.fill_rounded_rect(card, 8.0, pal.bg_grid_selected);
            gfx.stroke_rounded_rect(card, 8.0, pal.border_selected, 1.0);
        } else if is_press && !drag_active {
            gfx.fill_rounded_rect(card, 8.0, pal.bg_pressed);
            if !matches!(view_mode, ViewMode::SmallIcons) {
                gfx.stroke_rounded_rect(card, 8.0, pal.border_subtle, 1.0);
            }
        } else if is_hov && !drag_active {
            gfx.fill_rounded_rect(card, 8.0, pal.bg_hover);
            if !matches!(view_mode, ViewMode::SmallIcons) {
                gfx.stroke_rounded_rect(card, 8.0, pal.border_subtle, 1.0);
            }
        }

        let label = display_entry_name(entry, app.show_extensions, false);
        let sub: String = if !app.show_file_sizes {
            if entry.is_dir {
                "File folder".into()
            } else if matches!(view_mode, ViewMode::Tiles) {
                entry.kind.label().to_string()
            } else {
                String::new()
            }
        } else if entry.is_dir {
            if app.show_folder_sizes {
                if let Some(&(bytes, approx)) = app.folder_sizes.get(&entry.path) {
                    if approx { format!("{}+", format_size(bytes)) } else { format_size(bytes) }
                } else {
                    "File folder".into()
                }
            } else {
                "File folder".into()
            }
        } else if matches!(view_mode, ViewMode::Tiles) {
            if entry.size_label.is_empty() {
                entry.kind.label().to_string()
            } else {
                format!("{} · {}", entry.kind.label(), entry.size_label)
            }
        } else {
            entry.size_label.clone()
        };

        let cut_a = entry_cut_alpha(app, &entry.path);
        let name_col = dim_entry_color(if is_sel { pal.text_primary } else { pal.text_body }, cut_a);
        let renaming_here = inline_rename
            .as_ref()
            .map(|ir| ir.pane_id == pane_idx && ir.path == entry.path)
            .unwrap_or(false);

        if matches!(view_mode, ViewMode::SmallIcons) {
            let sm_box = (icon_side + 2.0).max(20.0);
            let icon_box = Rect::new(card.x + 8.0, card.y + (card.h - sm_box) * 0.5, sm_box, sm_box);
            draw_entry_icon_px(app, gfx, entry, icon_box, icon_side, icon_px, pal);
            let name_r = Rect::new(icon_box.x + sm_box + 6.0, card.y, (card.w - sm_box - 22.0).max(20.0), card.h);
            if renaming_here {
                let box_r = Rect::new(name_r.x - 4.0, card.y + 3.0, name_r.w + 8.0, (card.h - 6.0).max(20.0));
                if let Some(ref mut ir) = inline_rename {
                    draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui125, ir, pal);
                }
            } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
                draw_inline_batch_preview(gfx, name_r, FontKey::Ui125, &prev, false, pal);
            } else {
                let search_q = app.search_input.text.trim();
                if is_search && !search_q.is_empty() {
                    draw_text_highlighted(
                        gfx,
                        label,
                        search_q,
                        name_r,
                        FontKey::Ui125,
                        name_col,
                        TextAlign::Left,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(
                        label,
                        name_r,
                        FontKey::Ui125,
                        name_col,
                        TextAlign::Left,
                    );
                }
            }
        } else if matches!(view_mode, ViewMode::Tiles) {
            let tile_box = (icon_side + 2.0).max(42.0);
            let icon_box = Rect::new(card.x + 12.0, card.y + (card.h - tile_box) * 0.5, tile_box, tile_box);
            draw_entry_icon_px(app, gfx, entry, icon_box, icon_side, icon_px, pal);
            let tx = icon_box.x + tile_box + 10.0;
            let tw = (card.x + card.w - tx - 10.0).max(40.0);
            let name_r = Rect::new(tx, card.y + 12.0, tw, 18.0);
            if renaming_here {
                let box_r = Rect::new(name_r.x - 4.0, name_r.y - 2.0, name_r.w + 8.0, 22.0);
                if let Some(ref mut ir) = inline_rename {
                    draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui125, ir, pal);
                }
            } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
                draw_inline_batch_preview(gfx, name_r, FontKey::Ui125, &prev, false, pal);
            } else {
                let search_q = app.search_input.text.trim();
                if is_search && !search_q.is_empty() {
                    draw_text_highlighted(
                        gfx,
                        label,
                        search_q,
                        name_r,
                        FontKey::Ui125,
                        name_col,
                        TextAlign::Left,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(label, name_r, FontKey::Ui125, name_col, TextAlign::Left);
                }
            }
            gfx.draw_text(&sub, Rect::new(tx, card.y + 33.0, tw, 16.0), FontKey::Ui11, dim_entry_color(pal.text_muted, cut_a), TextAlign::Left);
        } else {
            let box_side = (icon_side + 6.0).min(card.w - 16.0);
            let icon_box = Rect::new(card.x + (card.w - box_side) * 0.5, card.y + 12.0, box_side, box_side);
            draw_entry_icon_px(app, gfx, &entry, icon_box, icon_side, icon_px, pal);
            match entry.cloud_state {
                crate::fs::CloudSyncState::OnlineOnly => {
                    let br = Rect::new(card.x + card.w - 22.0, card.y + 6.0, 14.0, 14.0);
                    gfx.draw_text(theme::icons::CLOUD, br, FontKey::Icon10, dim_entry_color(pal.text_muted, cut_a), TextAlign::Center);
                }
                crate::fs::CloudSyncState::AlwaysLocal => {
                    let br = Rect::new(card.x + card.w - 22.0, card.y + 6.0, 14.0, 14.0);
                    gfx.draw_text(theme::icons::CHECK, br, FontKey::Icon10, dim_entry_color(theme::ACCENT_GREEN, cut_a), TextAlign::Center);
                }
                _ => {}
            }

            let text_y = icon_box.y + box_side + 6.0;
            let name_r = Rect::new(card.x + 8.0, text_y, card.w - 16.0, 18.0);
            if renaming_here {
                let box_r = Rect::new(name_r.x - 3.0, name_r.y - 2.0, name_r.w + 6.0, 22.0);
                if let Some(ref mut ir) = inline_rename {
                    draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui125, ir, pal);
                }
            } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
                draw_inline_batch_preview(gfx, name_r, FontKey::Ui125, &prev, true, pal);
            } else {
                let search_q = app.search_input.text.trim();
                if is_search && !search_q.is_empty() {
                    draw_text_highlighted(
                        gfx,
                        label,
                        search_q,
                        name_r,
                        FontKey::Ui125,
                        name_col,
                        TextAlign::Center,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(label, name_r, FontKey::Ui125, name_col, TextAlign::Center);
                }
            }

            let sub_r = Rect::new(card.x + 8.0, text_y + 19.0, card.w - 16.0, 16.0);
            gfx.draw_text(&sub, sub_r, FontKey::Ui11, dim_entry_color(pal.text_dim, cut_a), TextAlign::Center);
        }

        if card.y + card.h > rect.y && card.y < rect.y + rect.h {
            let cy0 = card.y.max(rect.y);
            let cy1 = (card.y + card.h).min(rect.y + rect.h);
            let clipped_card = Rect::new(card.x, cy0, card.w, (cy1 - cy0).max(0.0));
            push_hit(app, clipped_card, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
        }
    }
    app.panes[pane_idx].visible_entries = entries;
    app.inline_rename = inline_rename;
    gfx.pop_clip();

    if active_drag_info(app).is_none() {
        draw_scrollbar_interactive(app, gfx, rect, content_h, scroll_y, Some(ScrollTarget::PaneVertical(pane_idx)), pal);
    }
}

fn draw_content_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let entries_len = app.panes[pane_idx].visible_entries.len();
    if entries_len == 0 {
        draw_pane_empty_state(app, gfx, rect, pane_idx, pal);
        return;
    }

    let pad_x = 18.0;
    let row_h = 54.0;
    let is_search = app.panes[pane_idx].is_search_mode;
    let use_date_groups = app.panes[pane_idx].group_by == GroupBy::Date
        && !is_search
        && app.panes[pane_idx].date_groups.last().map(|&(_, _, e)| e) == Some(entries_len);
    let grp_hdr_h = 28.0_f32;

    enum ContentRow {
        Header { group: DateGroup, collapsed: bool, y: f32 },
        Entry { idx: usize, y: f32 },
    }

    let content_h: f32 = if use_date_groups {
        let pane = &app.panes[pane_idx];
        let mut y_acc = 6.0_f32;
        for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
            if gi > 0 {
                y_acc += 6.0;
            }
            y_acc += grp_hdr_h;
            if !pane.collapsed_groups.contains(&g) {
                y_acc += (end - start) as f32 * row_h;
            }
        }
        y_acc + 8.0
    } else {
        12.0 + entries_len as f32 * row_h
    };

    let max_scroll = (content_h - rect.h).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_y = app.panes[pane_idx].scroll_y;

    let visible_rows: Vec<ContentRow> = if use_date_groups {
        let pane = &app.panes[pane_idx];
        let vis_end = scroll_y + rect.h + row_h;
        let mut out = Vec::with_capacity(((rect.h / row_h).ceil() as usize) + 8);
        let mut y_acc = 6.0_f32;
        for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
            if gi > 0 {
                y_acc += 6.0;
            }
            let collapsed = pane.collapsed_groups.contains(&g);
            if y_acc + grp_hdr_h >= scroll_y && y_acc <= vis_end {
                out.push(ContentRow::Header { group: g, collapsed, y: y_acc });
            }
            y_acc += grp_hdr_h;
            if !collapsed {
                let count = end - start;
                let sec_h = count as f32 * row_h;
                if y_acc + sec_h >= scroll_y && y_acc <= vis_end {
                    let first_rel = ((scroll_y - y_acc) / row_h).floor().max(0.0) as usize;
                    let last_rel = (((vis_end - y_acc) / row_h).ceil().max(0.0) as usize).min(count);
                    for rel in first_rel..last_rel {
                        out.push(ContentRow::Entry { idx: start + rel, y: y_acc + rel as f32 * row_h });
                    }
                }
                y_acc += sec_h;
            }
            if y_acc > vis_end {
                break;
            }
        }
        out
    } else {
        let first = ((scroll_y / row_h).floor() as usize).min(entries_len);
        let last = (first + (rect.h / row_h).ceil() as usize + 2).min(entries_len);
        (first..last)
            .map(|idx| ContentRow::Entry { idx, y: 6.0 + idx as f32 * row_h })
            .collect()
    };

    gfx.push_clip(rect);
    let entries = std::mem::take(&mut app.panes[pane_idx].visible_entries);
    let mut inline_rename = app.inline_rename.take();
    for disp in visible_rows {
        let (idx, y) = match disp {
            ContentRow::Header { group, collapsed, y } => {
                draw_date_group_header(app, gfx, rect, pad_x, rect.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                continue;
            }
            ContentRow::Entry { idx, y } => (idx, rect.y + y - scroll_y),
        };
        let row_r = Rect::new(rect.x + pad_x, y + 2.0, (rect.w - pad_x * 2.0 - 8.0).max(160.0), row_h - 4.0);
        let entry = &entries[idx];
        ensure_icon_for_entry_px(app, entry, 64);
        if entry.is_dir && !is_search {
            app.queue_missing_folder_size(entry);
        }

        let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
        let is_hov = ui_hovered(app, row_r);
        let drag_active = active_drag_info(app).is_some();
        let is_drop_dir = is_drag_drop_target(app, row_r, &entry.path, entry.is_dir);
        if is_drop_dir {
            gfx.fill_rounded_rect(row_r, 8.0, pal.selection_fill);
            gfx.stroke_rounded_rect(row_r, 8.0, pal.border_focus, 1.2);
        } else if is_sel {
            gfx.fill_rounded_rect(row_r, 8.0, pal.bg_selected);
        } else if is_hov && !drag_active {
            gfx.fill_rounded_rect(row_r, 8.0, pal.bg_hover);
        }
        gfx.draw_line(row_r.x + 8.0, y + row_h - 0.5, row_r.x + row_r.w - 8.0, y + row_h - 0.5, pal.border_row, 1.0);

        let cut_a = entry_cut_alpha(app, &entry.path);
        let c_side = (34.0 * app.settings.icon_size.scale()).clamp(26.0, 42.0);
        let icon_box = Rect::new(row_r.x + 10.0, row_r.y + (row_r.h - c_side) * 0.5, c_side, c_side);
        draw_entry_icon_px(app, gfx, entry, icon_box, c_side, 64, pal);

        let label = display_entry_name(entry, app.show_extensions, false);
        let left_x = row_r.x + 18.0 + c_side;
        let right_w = if row_r.w < 260.0 { 0.0 } else { (row_r.w * 0.34).clamp(72.0, 180.0) };
        let left_w = (row_r.x + row_r.w - left_x - if right_w > 0.0 { right_w + 18.0 } else { 10.0 }).max(40.0);
        let name_r = Rect::new(left_x, row_r.y + 6.0, left_w, 18.0);
        let renaming_here = inline_rename
            .as_ref()
            .map(|ir| ir.pane_id == pane_idx && ir.path == entry.path)
            .unwrap_or(false);
        let name_col = dim_entry_color(if is_sel { pal.text_primary } else { pal.text_body }, cut_a);
        if renaming_here {
            let box_r = Rect::new(name_r.x - 4.0, name_r.y - 2.0, name_r.w + 8.0, 22.0);
            if let Some(ref mut ir) = inline_rename {
                draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui13, ir, pal);
            }
        } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
            draw_inline_batch_preview(gfx, name_r, FontKey::Ui13, &prev, false, pal);
        } else {
            let search_q = app.search_input.text.trim();
            if is_search && !search_q.is_empty() {
                draw_text_highlighted(
                    gfx,
                    label,
                    search_q,
                    name_r,
                    FontKey::Ui13,
                    name_col,
                    TextAlign::Left,
                    app.settings.selection_accent.swatch_color(pal.is_dark),
                    pal.is_dark,
                );
            } else {
                gfx.draw_text(label, name_r, FontKey::Ui13, name_col, TextAlign::Left);
            }
        }
        let kind_str = if is_search {
            entry
                .path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| entry.display_rel.clone())
        } else if entry.is_dir {
            "File folder".to_string()
        } else {
            entry.kind.label().to_string()
        };
        gfx.draw_text(&kind_str, Rect::new(left_x, row_r.y + 26.0, left_w, 16.0), FontKey::Ui11, dim_entry_color(pal.text_muted, cut_a), TextAlign::Left);

        let right_x = row_r.x + row_r.w - right_w - 12.0;
        if right_w > 0.0 {
            let mod_lbl = display_modified_label(entry, app.settings.date_format);
            gfx.draw_text(&mod_lbl, Rect::new(right_x, row_r.y + 6.0, right_w, 18.0), FontKey::Ui115, dim_entry_color(pal.text_muted, cut_a), TextAlign::Right);
        }
        let sz_txt = if !app.show_file_sizes {
            String::new()
        } else if entry.is_dir {
            if app.show_folder_sizes {
                match app.folder_sizes.get(&entry.path) {
                    Some(&(bytes, approx)) => {
                        let fmt = format_size(bytes);
                        if approx { format!("{fmt}+") } else { fmt }
                    }
                    None => String::new(),
                }
            } else {
                String::new()
            }
        } else {
            entry.size_label.clone()
        };
        if right_w > 0.0 {
            gfx.draw_text(&sz_txt, Rect::new(right_x, row_r.y + 26.0, right_w, 16.0), FontKey::Ui11, dim_entry_color(pal.text_dim, cut_a), TextAlign::Right);
        }

        let hy0 = row_r.y.max(rect.y);
        let hy1 = (row_r.y + row_r.h).min(rect.y + rect.h);
        if hy1 > hy0 {
            push_hit(app, Rect::new(row_r.x, hy0, row_r.w, hy1 - hy0), HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
        }
    }
    app.panes[pane_idx].visible_entries = entries;
    app.inline_rename = inline_rename;
    gfx.pop_clip();
    if active_drag_info(app).is_none() {
        draw_scrollbar_interactive(app, gfx, rect, content_h, scroll_y, Some(ScrollTarget::PaneVertical(pane_idx)), pal);
    }
}

fn draw_home_section_header(
    app: &mut VelumApp,
    gfx: &Renderer,
    x: f32,
    y: f32,
    title: &str,
    collapsed: bool,
    sec_id: u8,
    pal: &Palette,
) {
    let hdr_w = gfx.measure_text(title, FontKey::Ui125Semi) + 34.0;
    let hdr_r = Rect::new(x - 4.0, y, hdr_w, 24.0);
    if ui_hovered(app, hdr_r) {
        gfx.fill_rounded_rect(hdr_r, 6.0, pal.bg_hover);
    }
    gfx.draw_text(
        if collapsed { theme::icons::CHEVRON_RIGHT } else { theme::icons::CHEVRON_DOWN },
        Rect::new(x, y, 16.0, 24.0),
        FontKey::Icon10,
        pal.text_muted,
        TextAlign::Center,
    );
    gfx.draw_text(
        title,
        Rect::new(x + 22.0, y, (hdr_w - 22.0).max(80.0), 24.0),
        FontKey::Ui125Semi,
        pal.text_primary,
        TextAlign::Left,
    );
    push_hit(app, hdr_r, HitAction::HomeToggleSection(sec_id), CursorKind::Pointer, None);
}

fn draw_date_group_header(
    app: &mut VelumApp,
    gfx: &Renderer,
    clip_rect: Rect,
    x_pad: f32,
    hy: f32,
    grp_hdr_h: f32,
    pane_idx: usize,
    group: DateGroup,
    collapsed: bool,
    pal: &Palette,
) {
    let hdr_hit_r = Rect::new(clip_rect.x + 8.0, hy + 1.0, (clip_rect.w - 16.0).max(40.0), grp_hdr_h - 2.0);
    let hov = ui_hovered(app, hdr_hit_r);
    let chev_col = if hov { pal.text_primary } else { pal.text_muted };
    let label_col = if hov { pal.text_primary } else { pal.text_secondary };
    gfx.draw_text(
        if collapsed { theme::icons::CHEVRON_RIGHT } else { theme::icons::CHEVRON_DOWN },
        Rect::new(clip_rect.x + x_pad - 2.0, hy, 16.0, grp_hdr_h),
        FontKey::Icon10,
        chev_col,
        TextAlign::Center,
    );
    gfx.draw_text(
        group.label(),
        Rect::new(clip_rect.x + x_pad + 18.0, hy, (clip_rect.w - x_pad * 2.0 - 18.0).max(60.0), grp_hdr_h),
        FontKey::Ui125Semi,
        label_col,
        TextAlign::Left,
    );
    if hdr_hit_r.y + hdr_hit_r.h > clip_rect.y && hdr_hit_r.y < clip_rect.y + clip_rect.h {
        let cy0 = hdr_hit_r.y.max(clip_rect.y);
        let cy1 = (hdr_hit_r.y + hdr_hit_r.h).min(clip_rect.y + clip_rect.h);
        push_hit(
            app,
            Rect::new(hdr_hit_r.x, cy0, hdr_hit_r.w, (cy1 - cy0).max(0.0)),
            HitAction::ToggleDateGroup { pane_id: pane_idx, group },
            CursorKind::Pointer,
            None,
        );
    }
}

fn cloud_provider_meta(name: &str) -> (u8, &'static str) {
    match name {
        "OneDrive" => (0, "Microsoft"),
        "Google Drive" => (1, "Google"),
        "iCloud" => (2, "Apple"),
        "Dropbox" => (3, "File sync"),
        "Proton Drive" => (4, "Encrypted"),
        "Box" => (5, "Enterprise"),
        "Mega" => (6, "Encrypted"),
        "Nextcloud" => (7, "Self-hosted"),
        "pCloud Drive" => (8, "Virtual drive"),
        "ownCloud" => (9, "Self-hosted"),
        "SynologyDrive" => (10, "NAS sync"),
        "Infomaniak kDrive" => (11, "Swiss cloud"),
        "Box Drive" => (5, "Enterprise"),
        "Lucid Link" => (12, "Media cloud"),
        "Jottacloud" => (13, "Backup & sync"),
        "Sync.com" => (14, "Encrypted"),
        "MagentaCLOUD" => (15, "Telekom"),
        "Yandex" => (16, "Yandex Disk"),
        "Seadrive" => (17, "Seafile"),
        "Nutstore" => (18, "Sync client"),
        "Autodesk" => (19, "CAD cloud"),
        "OX Drive" => (20, "Open-Xchange"),
        _ => (99, "Sync client"),
    }
}

fn draw_cloud_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    gfx.push_clip(rect);
    let x_pad = 30.0;
    let avail_w = (rect.w - x_pad * 2.0 - 10.0).max(220.0);
    let col_gap = 36.0;
    let cols = ((avail_w + col_gap) / 310.0).floor().clamp(1.0, 4.0) as usize;
    let col_w = (avail_w - col_gap * (cols - 1) as f32) / cols as f32;
    let row_h = 56.0;

    let connected = app.places.cloud_drives.clone();
    let providers = crate::fs::SUPPORTED_CLOUD_PROVIDERS;
    let mut available: Vec<(usize, &crate::fs::CloudProviderSpec)> = providers
        .iter()
        .enumerate()
        .filter(|(_, spec)| {
            let sp = crate::fs::CloudProvider::from_name(spec.name);
            !connected
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(spec.name) || (sp != crate::fs::CloudProvider::Other && c.provider == sp))
        })
        .collect();
    available.sort_by_key(|(_, spec)| cloud_provider_meta(spec.name).0);

    let conn_cols = cols.min(connected.len().max(1));
    let conn_col_w = (avail_w - col_gap * (conn_cols - 1) as f32) / conn_cols as f32;
    let conn_rows = if connected.is_empty() { 0 } else { (connected.len() + conn_cols - 1) / conn_cols };
    let avail_rows = (available.len() + cols - 1) / cols;
    let mut content_h = 79.0;
    if conn_rows > 0 {
        content_h += 22.0 + conn_rows as f32 * 52.0 + 22.0;
    }
    if avail_rows > 0 {
        content_h += 22.0 + avail_rows as f32 * row_h;
    }
    content_h += 24.0;

    let max_scroll = (content_h - rect.h).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_y = app.panes[pane_idx].scroll_y;
    let mut y = rect.y + 26.0 - scroll_y;
    let lx = rect.x + x_pad;

    gfx.draw_text(
        "Cloud Drives",
        Rect::new(lx, y, (avail_w - 84.0).max(80.0), 22.0),
        FontKey::Ui14Semi,
        pal.text_primary,
        TextAlign::Left,
    );
    let refresh_r = Rect::new(lx + avail_w - 72.0, y - 1.0, 72.0, 24.0);
    let refresh_hov = ui_hovered(app, refresh_r);
    if refresh_hov {
        gfx.fill_rounded_rect(refresh_r, 6.0, pal.bg_hover);
    }
    gfx.draw_text(
        theme::icons::REFRESH,
        Rect::new(refresh_r.x + 8.0, refresh_r.y, 14.0, refresh_r.h),
        FontKey::Icon12,
        if refresh_hov { pal.text_primary } else { pal.text_muted },
        TextAlign::Center,
    );
    gfx.draw_text(
        "Refresh",
        Rect::new(refresh_r.x + 25.0, refresh_r.y, 44.0, refresh_r.h),
        FontKey::Ui115,
        if refresh_hov { pal.text_primary } else { pal.text_muted },
        TextAlign::Left,
    );
    push_hit(app, refresh_r, HitAction::NavRefresh, CursorKind::Pointer, Some("Rescan installed cloud drives (F5)"));

    y += 23.0;
    gfx.draw_text(
        "Installed sync clients appear in the sidebar automatically.",
        Rect::new(lx, y, avail_w, 18.0),
        FontKey::Ui12,
        pal.text_muted,
        TextAlign::Left,
    );
    y += 30.0;

    if !connected.is_empty() {
        gfx.draw_text(
            "Connected",
            Rect::new(lx, y, avail_w, 18.0),
            FontKey::Ui11,
            pal.text_dim,
            TextAlign::Left,
        );
        y += 22.0;
        for (i, info) in connected.iter().enumerate() {
            let r = i / conn_cols;
            let c = i % conn_cols;
            let ry = y + r as f32 * 52.0;
            let rx = lx + c as f32 * (conn_col_w + col_gap);
            let row_r = Rect::new(rx - 8.0, ry, conn_col_w + 16.0, 48.0);
            if row_r.y + row_r.h >= rect.y && row_r.y <= rect.y + rect.h {
                let hov = ui_hovered(app, row_r);
                if hov {
                    gfx.fill_rounded_rect(row_r, 8.0, pal.bg_hover);
                }
                let icon_box = Rect::new(rx, ry + 12.0, 24.0, 24.0);
                let nav_key = format!("nav:cloud-{i}");
                if let Some(bmp) = app.icon_cache.get(&nav_key).or_else(|| {
                    if info.provider == crate::fs::CloudProvider::OneDrive {
                        app.icon_cache.get("stock:onedrive")
                    } else {
                        None
                    }
                }) {
                    draw_bitmap_fit(gfx, bmp, icon_box, 1.0);
                } else {
                    draw_cloud_provider_logo(app, gfx, icon_box, &info.name, pal.is_dark);
                }

                let sub = if let Some(ref acct) = info.account_label {
                    acct.clone()
                } else {
                    info.path.to_string_lossy().to_string()
                };
                let text_x = rx + 36.0;
                let text_w = (conn_col_w - 60.0).max(60.0);
                gfx.draw_text(
                    &info.name,
                    Rect::new(text_x, ry + 7.0, text_w, 18.0),
                    FontKey::Ui13,
                    pal.text_primary,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &sub,
                    Rect::new(text_x, ry + 25.0, text_w, 16.0),
                    FontKey::Ui11,
                    pal.text_muted,
                    TextAlign::Left,
                );
                if hov {
                    gfx.draw_text(
                        theme::icons::CHEVRON_RIGHT,
                        Rect::new(rx + conn_col_w - 16.0, ry, 16.0, 48.0),
                        FontKey::Icon10,
                        pal.text_secondary,
                        TextAlign::Center,
                    );
                }
                if r + 1 < conn_rows && !hov {
                    gfx.draw_line(text_x, ry + 48.5, rx + conn_col_w, ry + 48.5, pal.border_row, 1.0);
                }
                if let Some(ref exe) = info.launch_exe {
                    if !app.cached_is_dir(&info.path) {
                        push_hit(
                            app,
                            row_r,
                            HitAction::LaunchCloud {
                                name: info.name.clone(),
                                provider: info.provider,
                                exe: exe.clone(),
                            },
                            CursorKind::Pointer,
                            Some("Start client"),
                        );
                    } else {
                        push_hit(app, row_r, HitAction::HomeItem { pane_id: pane_idx, path: info.path.clone() }, CursorKind::Pointer, Some("Open folder"));
                    }
                } else {
                    push_hit(app, row_r, HitAction::HomeItem { pane_id: pane_idx, path: info.path.clone() }, CursorKind::Pointer, Some("Open folder"));
                }
            }
        }
        y += conn_rows as f32 * 52.0 + 22.0;
    }

    if !available.is_empty() {
        gfx.draw_text(
            if connected.is_empty() { "Supported providers" } else { "Available" },
            Rect::new(lx, y, avail_w, 18.0),
            FontKey::Ui11,
            pal.text_dim,
            TextAlign::Left,
        );
        y += 22.0;
        for (pos, &(spec_idx, spec)) in available.iter().enumerate() {
            let r = pos / cols;
            let c = pos % cols;
            let ry = y + r as f32 * row_h;
            let rx = lx + c as f32 * (col_w + col_gap);
            if ry + row_h < rect.y || ry > rect.y + rect.h {
                continue;
            }
            let row_r = Rect::new(rx - 8.0, ry + 2.0, col_w + 16.0, row_h - 4.0);
            let hov = ui_hovered(app, row_r);
            if hov {
                gfx.fill_rounded_rect(row_r, 8.0, pal.bg_hover);
            }

            let icon_box = Rect::new(rx, ry + (row_h - 24.0) * 0.5, 24.0, 24.0);
            draw_cloud_provider_logo(app, gfx, icon_box, spec.name, pal.is_dark);

            let text_x = rx + 36.0;
            let text_w = (col_w - 88.0).max(60.0);
            let (_, tagline) = cloud_provider_meta(spec.name);
            gfx.draw_text(
                spec.name,
                Rect::new(text_x, ry + 11.0, text_w, 18.0),
                FontKey::Ui125,
                if hov { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            gfx.draw_text(
                tagline,
                Rect::new(text_x, ry + 28.0, text_w, 16.0),
                FontKey::Ui11,
                if hov { pal.text_muted } else { pal.text_dim },
                TextAlign::Left,
            );
            gfx.draw_text(
                "Get ↗",
                Rect::new(rx + col_w - 48.0, ry, 48.0, row_h),
                FontKey::Ui115,
                if hov { pal.text_primary } else { pal.text_dim },
                TextAlign::Right,
            );
            let show_sep = pos + cols < available.len();
            if show_sep && !hov {
                gfx.draw_line(text_x, ry + row_h - 0.5, rx + col_w, ry + row_h - 0.5, pal.border_row, 1.0);
            }

            if row_r.y + row_r.h > rect.y && row_r.y < rect.y + rect.h {
                let hy0 = row_r.y.max(rect.y);
                let hy1 = (row_r.y + row_r.h).min(rect.y + rect.h);
                if hy1 > hy0 {
                    push_hit(app, Rect::new(row_r.x, hy0, row_r.w, hy1 - hy0), HitAction::CloudOpenDownload(spec_idx), CursorKind::Pointer, Some("Open download page"));
                }
            }
        }
    }

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, rect, content_h, scroll_y, Some(ScrollTarget::PaneVertical(pane_idx)), pal);
}

fn draw_home_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    gfx.push_clip(rect);
    let x_pad = 24.0;
    let gap = 12.0;
    let avail_w = (rect.w - x_pad * 2.0 - 10.0).max(220.0);

    let qa_collapsed = app.panes[pane_idx].home_qa_collapsed;
    let drives_collapsed = app.panes[pane_idx].home_drives_collapsed;
    let recent_collapsed = app.panes[pane_idx].home_recent_collapsed;

    let mut qa_items: Vec<(String, String, String, std::path::PathBuf, bool)> = Vec::new();
    let standard_qa = [
        ("Desktop", "qa:desktop", app.places.desktop.clone()),
        ("Downloads", "qa:downloads", app.places.downloads.clone()),
        ("Documents", "qa:documents", app.places.documents.clone()),
        ("Pictures", "qa:pictures", app.places.pictures.clone()),
        ("Music", "qa:music", app.places.music.clone()),
        ("Videos", "qa:videos", app.places.videos.clone()),
    ];
    for (label, icon_key, path) in standard_qa {
        if is_pinned_in_quick_access(&app.places, &app.settings, &path) && app.cached_is_dir(&path) {
            qa_items.push((label.into(), "Stored locally".into(), icon_key.into(), path, true));
        }
    }
    if let Some(ref repos) = app.places.repos {
        if is_pinned_in_quick_access(&app.places, &app.settings, repos) && app.cached_is_dir(repos) {
            let label = repos.file_name().and_then(|s| s.to_str()).unwrap_or("Projects").to_string();
            let sub = repos
                .strip_prefix(&app.places.home)
                .ok()
                .and_then(|p| p.parent())
                .map(|p| p.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Stored locally".into());
            qa_items.push((label, sub, "qa:repos".into(), repos.clone(), false));
        }
    }
    for custom in &app.settings.pinned_qa_paths {
        if app.cached_is_dir(custom)
            && is_pinned_in_quick_access(&app.places, &app.settings, custom)
            && !qa_items
                .iter()
                .any(|(_, _, _, p, _)| p.to_string_lossy().trim_end_matches(['\\', '/']).eq_ignore_ascii_case(custom.to_string_lossy().trim_end_matches(['\\', '/'])))
        {
            let label = custom
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| custom.to_string_lossy().to_string());
            qa_items.push((label, "Pinned folder".into(), "__folder_jumbo__".into(), custom.clone(), true));
        }
    }

    let drives = app.panes[pane_idx].home_drives.clone();
    let recent_len = app.panes[pane_idx].visible_entries.len();

    let qa_cols = ((avail_w + gap) / 236.0).floor().clamp(1.0, 4.0) as usize;
    let qa_cell_w = (avail_w - gap * (qa_cols - 1) as f32) / qa_cols as f32;
    let qa_cell_h = 56.0;
    let qa_rows = if qa_items.is_empty() { 0 } else { (qa_items.len() + qa_cols - 1) / qa_cols };

    let drv_cols = ((avail_w + gap) / 256.0).floor().clamp(1.0, 4.0) as usize;
    let drv_cell_w = (avail_w - gap * (drv_cols - 1) as f32) / drv_cols as f32;
    let drv_cell_h = 62.0;
    let drv_rows = if drives.is_empty() { 0 } else { (drives.len() + drv_cols - 1) / drv_cols };

    let row_h = app.settings.row_density.list_row_height();
    let mut total_h = 18.0;
    if qa_rows > 0 {
        total_h += 30.0;
        if !qa_collapsed {
            total_h += qa_rows as f32 * qa_cell_h + (qa_rows.saturating_sub(1)) as f32 * gap + 18.0;
        }
        total_h += 6.0;
    }
    if drv_rows > 0 {
        total_h += 30.0;
        if !drives_collapsed {
            total_h += drv_rows as f32 * drv_cell_h + (drv_rows.saturating_sub(1)) as f32 * gap + 18.0;
        }
        total_h += 6.0;
    }
    total_h += 30.0;
    if !recent_collapsed {
        total_h += 28.0 + (recent_len.max(1) as f32) * row_h;
    }
    total_h += 18.0;

    let max_scroll = (total_h - rect.h).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_y = app.panes[pane_idx].scroll_y;
    let selected_home = app.panes[pane_idx].home_selected.clone();

    let mut cy = rect.y + 18.0 - scroll_y;

    if qa_rows > 0 {
        if cy + 24.0 >= rect.y && cy <= rect.y + rect.h {
            draw_home_section_header(app, gfx, rect.x + x_pad, cy, "Quick access", qa_collapsed, 0, pal);
        }
        cy += 30.0;
        if !qa_collapsed {
            for (i, (label, sub, icon_key, path, pinned)) in qa_items.iter().enumerate() {
                let r_idx = i / qa_cols;
                let c_idx = i % qa_cols;
                let cx = rect.x + x_pad + c_idx as f32 * (qa_cell_w + gap);
                let card_y = cy + r_idx as f32 * (qa_cell_h + gap);
                let card = Rect::new(cx, card_y, qa_cell_w, qa_cell_h);
                if card.y + card.h >= rect.y && card.y <= rect.y + rect.h {
                    let is_sel = selected_home.as_ref() == Some(path);
                    let is_hov = ui_hovered(app, card);
                    let is_press = ui_pressed(app, card);
                    let drag_active = active_drag_info(app).is_some();
                    let is_drop_dir = is_drag_drop_dir(app, card, path);
                    if is_drop_dir {
                        gfx.fill_rounded_rect(card, 8.0, pal.selection_fill);
                        gfx.stroke_rounded_rect(card, 8.0, pal.border_focus, 1.3);
                    } else if is_sel {
                        gfx.fill_rounded_rect(card, 8.0, pal.bg_selected);
                        gfx.stroke_rounded_rect(card, 8.0, pal.border_selected, 1.0);
                    } else if is_press && !drag_active {
                        gfx.fill_rounded_rect(card, 8.0, pal.bg_pressed);
                    } else if is_hov && !drag_active {
                        gfx.fill_rounded_rect(card, 8.0, pal.bg_hover);
                    }

                    let icon_box = Rect::new(card.x + 10.0, card.y + 10.0, 36.0, 36.0);
                    if app.settings.icon_style == crate::theme::IconStyle::Minimal {
                        let gl = if path == &app.places.desktop { theme::icons::MONITOR } else { theme::icons::FOLDER };
                        gfx.draw_text(gl, icon_box, FontKey::Icon22, theme::ACCENT_CYAN, TextAlign::Center);
                    } else if let Some(bmp) = app.icon_cache.get(icon_key).or_else(|| app.icon_cache.get("__folder_jumbo__")).or_else(|| app.icon_cache.get("__folder_sm__")) {
                        draw_bitmap_fit(gfx, bmp, icon_box, 1.0);
                    } else {
                        gfx.draw_text(theme::icons::FOLDER, icon_box, FontKey::Icon22, theme::ACCENT_AMBER, TextAlign::Center);
                    }

                    let tx = card.x + 56.0;
                    let tw = (card.w - 64.0).max(40.0);
                    gfx.draw_text(label, Rect::new(tx, card.y + 9.0, tw, 18.0), FontKey::Ui125, if is_sel { pal.text_primary } else { pal.text_body }, TextAlign::Left);
                    gfx.draw_text(sub, Rect::new(tx, card.y + 29.0, tw - 16.0, 16.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
                    if *pinned {
                        let sub_w = gfx.measure_text(sub, FontKey::Ui11);
                        if sub_w + 18.0 < tw {
                            gfx.draw_text(theme::icons::PIN, Rect::new(tx + sub_w + 6.0, card.y + 30.0, 12.0, 14.0), FontKey::Icon10, pal.text_dim, TextAlign::Center);
                        }
                    }

                    let hy0 = card.y.max(rect.y);
                    let hy1 = (card.y + card.h).min(rect.y + rect.h);
                    if hy1 > hy0 {
                        push_hit(app, Rect::new(card.x, hy0, card.w, hy1 - hy0), HitAction::HomeItem { pane_id: pane_idx, path: path.clone() }, CursorKind::Pointer, Some("Double-click to open"));
                    }
                }
            }
            cy += qa_rows as f32 * qa_cell_h + (qa_rows.saturating_sub(1)) as f32 * gap + 18.0;
        }
        cy += 6.0;
    }

    if drv_rows > 0 {
        if cy + 24.0 >= rect.y && cy <= rect.y + rect.h {
            draw_home_section_header(app, gfx, rect.x + x_pad, cy, "Devices and drives", drives_collapsed, 1, pal);
        }
        cy += 30.0;
        if !drives_collapsed {
            for (i, d) in drives.iter().enumerate() {
                let r_idx = i / drv_cols;
                let c_idx = i % drv_cols;
                let cx = rect.x + x_pad + c_idx as f32 * (drv_cell_w + gap);
                let card_y = cy + r_idx as f32 * (drv_cell_h + gap);
                let card = Rect::new(cx, card_y, drv_cell_w, drv_cell_h);
                if card.y + card.h >= rect.y && card.y <= rect.y + rect.h {
                    let is_sel = selected_home.as_ref() == Some(&d.path);
                    let is_hov = ui_hovered(app, card);
                    let drag_active = active_drag_info(app).is_some();
                    if is_drag_drop_dir(app, card, &d.path) {
                        gfx.fill_rounded_rect(card, 8.0, pal.selection_fill);
                        gfx.stroke_rounded_rect(card, 8.0, pal.border_focus, 1.3);
                    } else if is_sel {
                        gfx.fill_rounded_rect(card, 8.0, pal.bg_selected);
                        gfx.stroke_rounded_rect(card, 8.0, pal.border_selected, 1.0);
                    } else if is_hov && !drag_active {
                        gfx.fill_rounded_rect(card, 8.0, pal.bg_hover);
                    }

                    let cloud_info = app
                        .cloud_drive_for_path(&d.path)
                        .map(|(_, c)| (c.name.clone(), c.is_virtual_drive, c.account_label.clone(), c.quota_used_bytes, c.quota_total_bytes));
                    let is_virtual_cloud = cloud_info.as_ref().is_some_and(|(_, v, _, _, _)| *v)
                        || d.label.to_ascii_lowercase().starts_with("google drive");
                    let display_label = if is_virtual_cloud {
                        cloud_info
                            .as_ref()
                            .map(|(n, _, _, _, _)| n.as_str())
                            .unwrap_or(&d.label)
                            .split(" (")
                            .next()
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&d.label)
                            .to_string()
                    } else {
                        d.label.clone()
                    };

                    let icon_box = Rect::new(card.x + 10.0, card.y + 12.0, 38.0, 38.0);
                    if let Some((ref cname, _, _, _, _)) = cloud_info {
                        let logo_box = Rect::new(card.x + 13.0, card.y + 15.0, 32.0, 32.0);
                        draw_cloud_provider_logo(app, gfx, logo_box, cname, pal.is_dark);
                    } else if d.label.to_ascii_lowercase().starts_with("google drive") {
                        let logo_box = Rect::new(card.x + 13.0, card.y + 15.0, 32.0, 32.0);
                        draw_cloud_provider_logo(app, gfx, logo_box, "Google Drive", pal.is_dark);
                    } else {
                        let drive_key = format!("drive:{}", d.id);
                        if let Some(bmp) = app.icon_cache.get(&drive_key).or_else(|| app.icon_cache.get("stock:drive")) {
                            draw_bitmap_fit(gfx, bmp, icon_box, 1.0);
                        } else {
                            gfx.draw_text(theme::icons::DRIVE, icon_box, FontKey::Icon22, pal.text_secondary, TextAlign::Center);
                        }
                    }

                    let tx = card.x + 58.0;
                    let tw = (card.w - 70.0).max(60.0);
                    if is_virtual_cloud {
                        let email_opt = cloud_info.as_ref().and_then(|(_, _, e, _, _)| e.as_deref());
                        let quota = cloud_info.as_ref().and_then(|(_, _, _, u, t)| u.zip(*t)).filter(|&(_, t)| t > 0);
                        let draw_title_and_email = |y_top: f32| {
                            let lbl_w = gfx.measure_text(&display_label, FontKey::Ui125);
                            gfx.draw_text(&display_label, Rect::new(tx, y_top, tw, 18.0), FontKey::Ui125, if is_sel { pal.text_primary } else { pal.text_body }, TextAlign::Left);
                            if let Some(acct) = email_opt {
                                let ex = tx + lbl_w + 8.0;
                                let ew = tw - lbl_w - 8.0;
                                if ew > 40.0 {
                                    gfx.draw_text(acct, Rect::new(ex, y_top + 1.0, ew, 16.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);
                                }
                            }
                        };
                        if let Some((used_b, total_b)) = quota {
                            draw_title_and_email(card.y + 8.0);
                            let bar_w = tw.min(205.0);
                            let bar_r = Rect::new(tx, card.y + 28.0, bar_w, 8.0);
                            let track_col = if pal.is_dark {
                                Color::rgba(255, 255, 255, 0.14)
                            } else {
                                Color::rgba(0, 0, 0, 0.11)
                            };
                            gfx.fill_rounded_rect(bar_r, 3.0, track_col);
                            let used_ratio = (used_b as f64 / total_b as f64).clamp(0.0, 1.0) as f32;
                            let fill_w = (bar_r.w * used_ratio).max(if used_ratio > 0.0 { 3.0 } else { 0.0 });
                            let fill_col = if used_ratio >= 0.90 {
                                Color::rgb(0xd1, 0x34, 0x38)
                            } else {
                                Color::rgb(0x00, 0x78, 0xd4)
                            };
                            gfx.fill_rounded_rect(Rect::new(bar_r.x, bar_r.y, fill_w, bar_r.h), 3.0, fill_col);
                            let fmt_q = |b: u64| -> String {
                                let tb = b as f64 / 1_099_511_627_776.0;
                                let gb = b as f64 / 1_073_741_824.0;
                                if tb >= 1.0 {
                                    if (tb - tb.round()).abs() < 0.05 {
                                        format!("{:.0} TB", tb.round())
                                    } else {
                                        format!("{:.1} TB", tb)
                                    }
                                } else if gb >= 100.0 {
                                    format!("{:.0} GB", gb)
                                } else if gb >= 1.0 {
                                    format!("{:.1} GB", gb)
                                } else {
                                    format_size(b)
                                }
                            };
                            let cap_str = format!("{} used of {}", fmt_q(used_b), fmt_q(total_b));
                            gfx.draw_text(&cap_str, Rect::new(tx, card.y + 40.0, tw, 16.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
                        } else {
                            draw_title_and_email(card.y + 12.0);
                            let my_drive = d.path.join("My Drive");
                            let usage_txt = app
                                .folder_sizes
                                .get(&my_drive)
                                .or_else(|| app.folder_sizes.get(&d.path))
                                .map(|&(bytes, approx)| {
                                    let fmt = format_size(bytes);
                                    if approx { format!("{fmt}+ used") } else { format!("{fmt} used") }
                                })
                                .unwrap_or_else(|| "Cloud storage".to_string());
                            gfx.draw_text(&usage_txt, Rect::new(tx, card.y + 32.0, tw, 16.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
                        }
                    } else {
                        gfx.draw_text(&display_label, Rect::new(tx, card.y + 8.0, tw, 18.0), FontKey::Ui125, if is_sel { pal.text_primary } else { pal.text_body }, TextAlign::Left);

                        let bar_w = tw.min(205.0);
                        let bar_r = Rect::new(tx, card.y + 28.0, bar_w, 8.0);
                        let track_col = if pal.is_dark {
                            Color::rgba(255, 255, 255, 0.14)
                        } else {
                            Color::rgba(0, 0, 0, 0.11)
                        };
                        gfx.fill_rounded_rect(bar_r, 3.0, track_col);
                        if d.total_bytes > 0 {
                            let used_ratio = ((d.total_bytes.saturating_sub(d.free_bytes)) as f64 / d.total_bytes as f64) as f32;
                            let fill_w = (bar_r.w * used_ratio.clamp(0.0, 1.0)).max(if used_ratio > 0.0 { 3.0 } else { 0.0 });
                            let fill_col = if used_ratio >= 0.90 {
                                Color::rgb(0xd1, 0x34, 0x38)
                            } else {
                                Color::rgb(0x00, 0x78, 0xd4)
                            };
                            gfx.fill_rounded_rect(Rect::new(bar_r.x, bar_r.y, fill_w, bar_r.h), 3.0, fill_col);
                        }

                        let cap_str = format_drive_space(d.free_bytes, d.total_bytes);
                        gfx.draw_text(&cap_str, Rect::new(tx, card.y + 40.0, tw, 16.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
                    }

                    let hy0 = card.y.max(rect.y);
                    let hy1 = (card.y + card.h).min(rect.y + rect.h);
                    if hy1 > hy0 {
                        push_hit(app, Rect::new(card.x, hy0, card.w, hy1 - hy0), HitAction::HomeItem { pane_id: pane_idx, path: d.path.clone() }, CursorKind::Pointer, Some("Double-click to open"));
                    }
                }
            }
            cy += drv_rows as f32 * drv_cell_h + (drv_rows.saturating_sub(1)) as f32 * gap + 18.0;
        }
        cy += 6.0;
    }

    if cy + 24.0 >= rect.y && cy <= rect.y + rect.h {
        draw_home_section_header(app, gfx, rect.x + x_pad, cy, "Recent", recent_collapsed, 2, pal);
    }
    cy += 30.0;

    if !recent_collapsed {
        let w_loc = avail_w * 0.22;
        let w_mod = avail_w * 0.20;
        let w_size = if app.show_file_sizes { avail_w * 0.14 } else { 0.0 };
        let w_name = avail_w - w_loc - w_mod - w_size;

        if cy + 28.0 >= rect.y && cy <= rect.y + rect.h {
            let hx = rect.x + x_pad;
            gfx.draw_text("Name", Rect::new(hx + 4.0, cy, w_name - 4.0, 24.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);
            gfx.draw_text("Location", Rect::new(hx + w_name, cy, w_loc, 24.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);
            gfx.draw_text("Date modified", Rect::new(hx + w_name + w_loc, cy, w_mod, 24.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);
            if w_size > 0.0 {
                gfx.draw_text("Size", Rect::new(hx + w_name + w_loc + w_mod, cy, w_size, 24.0), FontKey::Ui11, pal.text_dim, TextAlign::Right);
            }
            gfx.draw_line(hx, cy + 25.5, hx + avail_w, cy + 25.5, pal.border_subtle, 1.0);
        }
        cy += 28.0;

        if recent_len == 0 {
            if cy + row_h >= rect.y && cy <= rect.y + rect.h {
                let msg = if app.panes[pane_idx].loading { "Loading recent files..." } else { "No recent files found" };
                gfx.draw_text(msg, Rect::new(rect.x + x_pad, cy, avail_w, row_h), FontKey::Ui125, pal.text_dim, TextAlign::Left);
            }
        } else {
            let entries = std::mem::take(&mut app.panes[pane_idx].visible_entries);
            for idx in 0..recent_len {
                let ry = cy + idx as f32 * row_h;
                if ry + row_h < rect.y {
                    continue;
                }
                if ry > rect.y + rect.h {
                    break;
                }
                let entry = &entries[idx];
                ensure_icon_for_entry(app, entry, false);
                let row_r = Rect::new(rect.x + x_pad - 6.0, ry + 1.0, avail_w + 12.0, row_h - 2.0);
                let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
                let is_hov = ui_hovered(app, row_r);
                if is_sel {
                    gfx.fill_rounded_rect(row_r, 6.0, pal.bg_selected);
                } else if is_hov {
                    gfx.fill_rounded_rect(row_r, 6.0, pal.bg_hover);
                }
                gfx.draw_line(
                    rect.x + x_pad,
                    ry + row_h - 0.5,
                    rect.x + x_pad + avail_w,
                    ry + row_h - 0.5,
                    pal.border_row,
                    1.0,
                );

                let cut_a = entry_cut_alpha(app, &entry.path);
                let hx = rect.x + x_pad;
                let icon_r = Rect::new(hx, row_r.y, 20.0, row_r.h);
                draw_entry_icon(app, gfx, entry, icon_r, 18.0, pal);
                let recent_label = display_entry_name(entry, app.show_extensions, false);
                gfx.draw_text(
                    recent_label,
                    Rect::new(hx + 28.0, row_r.y, (w_name - 36.0).max(40.0), row_r.h),
                    FontKey::Ui13,
                    dim_entry_color(if is_sel { pal.text_primary } else { pal.text_body }, cut_a),
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &entry.display_rel,
                    Rect::new(hx + w_name, row_r.y, (w_loc - 8.0).max(30.0), row_r.h),
                    FontKey::Ui12,
                    dim_entry_color(pal.text_muted, cut_a),
                    TextAlign::Left,
                );
                let mod_lbl = display_modified_label(entry, app.settings.date_format);
                gfx.draw_text(
                    &mod_lbl,
                    Rect::new(hx + w_name + w_loc, row_r.y, (w_mod - 8.0).max(30.0), row_r.h),
                    FontKey::Ui12,
                    dim_entry_color(pal.text_muted, cut_a),
                    TextAlign::Left,
                );
                if w_size > 0.0 {
                    gfx.draw_text(
                        &entry.size_label,
                        Rect::new(hx + w_name + w_loc + w_mod, row_r.y, w_size, row_r.h),
                        FontKey::Ui12,
                        dim_entry_color(pal.text_muted, cut_a),
                        TextAlign::Right,
                    );
                }
                let hy0 = row_r.y.max(rect.y);
                let hy1 = (row_r.y + row_r.h).min(rect.y + rect.h);
                if hy1 > hy0 {
                    push_hit(app, Rect::new(row_r.x, hy0, row_r.w, hy1 - hy0), HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
                }
            }
            app.panes[pane_idx].visible_entries = entries;
        }
    }

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, rect, total_h, scroll_y, Some(ScrollTarget::PaneVertical(pane_idx)), pal);
}

fn draw_miller_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let col_w = theme::MILLER_COL_WIDTH;
    let row_h = theme::MILLER_ROW_HEIGHT;
    let num_cols = app.panes[pane_idx].miller_cols.len();
    if num_cols == 0 {
        draw_list_pane(app, gfx, rect, pane_idx, pal);
        return;
    }

    let total_w = num_cols as f32 * col_w;
    let max_sx = (total_w - rect.w).max(0.0);
    app.panes[pane_idx].miller_scroll_x = app.panes[pane_idx].miller_scroll_x.clamp(0.0, max_sx);
    app.panes[pane_idx].miller_target_scroll_x = app.panes[pane_idx].miller_target_scroll_x.clamp(0.0, max_sx);
    let sx = app.panes[pane_idx].miller_scroll_x;
    let col_view_h = if max_sx > 1.0 { (rect.h - 10.0).max(20.0) } else { rect.h };

    for col_idx in 0..num_cols {
        let cx = rect.x + col_idx as f32 * col_w - sx;
        if cx + col_w < rect.x || cx > rect.x + rect.w {
            continue;
        }
        let col_rect = Rect::new(cx, rect.y, col_w, col_view_h);
        let col_dir = app.panes[pane_idx].miller_cols[col_idx].dir.clone();
        let col_drop = is_drag_drop_dir(app, col_rect, &col_dir);
        if col_drop {
            gfx.fill_rounded_rect(col_rect.inset(2.0, 2.0), 6.0, pal.selection_fill.with_alpha(pal.selection_fill.a * 0.45));
            gfx.stroke_rounded_rect(col_rect.inset(2.0, 2.0), 6.0, pal.border_focus, 1.2);
        }
        gfx.draw_line(
            col_rect.x + col_rect.w - 0.5,
            col_rect.y,
            col_rect.x + col_rect.w - 0.5,
            col_rect.y + col_rect.h,
            pal.border_subtle,
            1.0,
        );
        let col_vx0 = col_rect.x.max(rect.x);
        let col_vx1 = (col_rect.x + col_rect.w).min(rect.x + rect.w);
        if col_vx1 > col_vx0 {
            push_hit(
                app,
                Rect::new(col_vx0, col_rect.y, col_vx1 - col_vx0, col_rect.h),
                HitAction::MillerColBg { pane_id: pane_idx, col_idx },
                CursorKind::Arrow,
                None,
            );
        }

        let count = app.panes[pane_idx].miller_cols[col_idx].entries.len();
        let use_miller_groups = col_idx + 1 == num_cols
            && app.panes[pane_idx].group_by == GroupBy::Date
            && !app.panes[pane_idx].is_search_mode
            && app.panes[pane_idx].miller_cols[col_idx].dir == app.panes[pane_idx].dir
            && app.panes[pane_idx].date_groups.last().map(|&(_, _, e)| e) == Some(count);
        let grp_hdr_h = 26.0_f32;
        let col_content_h = if use_miller_groups {
            let pane = &app.panes[pane_idx];
            let mut y_acc = 6.0_f32;
            for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
                if gi > 0 {
                    y_acc += 6.0;
                }
                y_acc += grp_hdr_h;
                if !pane.collapsed_groups.contains(&g) {
                    y_acc += (end - start) as f32 * row_h;
                }
            }
            y_acc + 8.0
        } else {
            8.0 + count as f32 * row_h
        };
        let col_max_scroll = (col_content_h - col_rect.h).max(0.0);
        {
            let c = &mut app.panes[pane_idx].miller_cols[col_idx];
            c.max_scroll = col_max_scroll;
            c.scroll_y = c.scroll_y.clamp(0.0, col_max_scroll);
            c.target_scroll_y = c.target_scroll_y.clamp(0.0, col_max_scroll);
        }
        let scroll_y = app.panes[pane_idx].miller_cols[col_idx].scroll_y;
        let sel_idx = app.panes[pane_idx].miller_cols[col_idx].selected;

        enum MillerItem {
            Header { group: DateGroup, collapsed: bool, y: f32 },
            Entry { row_idx: usize, y: f32 },
        }

        let visible_miller: Vec<MillerItem> = if use_miller_groups {
            let pane = &app.panes[pane_idx];
            let vis_end = scroll_y + col_rect.h + row_h;
            let mut out = Vec::with_capacity(((col_rect.h / row_h).ceil() as usize) + 8);
            let mut y_acc = 6.0_f32;
            for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
                if gi > 0 {
                    y_acc += 6.0;
                }
                let collapsed = pane.collapsed_groups.contains(&g);
                if y_acc + grp_hdr_h >= scroll_y && y_acc <= vis_end {
                    out.push(MillerItem::Header { group: g, collapsed, y: y_acc });
                }
                y_acc += grp_hdr_h;
                if !collapsed {
                    let count_g = end - start;
                    let sec_h = count_g as f32 * row_h;
                    if y_acc + sec_h >= scroll_y && y_acc <= vis_end {
                        let first_rel = ((scroll_y - y_acc) / row_h).floor().max(0.0) as usize;
                        let last_rel = (((vis_end - y_acc) / row_h).ceil().max(0.0) as usize).min(count_g);
                        for rel in first_rel..last_rel {
                            out.push(MillerItem::Entry { row_idx: start + rel, y: y_acc + rel as f32 * row_h });
                        }
                    }
                    y_acc += sec_h;
                }
                if y_acc > vis_end {
                    break;
                }
            }
            out
        } else {
            let first = ((scroll_y / row_h).floor() as usize).min(count);
            let last = (first + ((col_rect.h / row_h).ceil() as usize) + 2).min(count);
            (first..last)
                .map(|row_idx| MillerItem::Entry { row_idx, y: 4.0 + row_idx as f32 * row_h })
                .collect()
        };

        gfx.push_clip(col_rect);
        let col_scrollable = col_content_h > col_rect.h + 1.0;
        let entries = std::mem::take(&mut app.panes[pane_idx].miller_cols[col_idx].entries);
        let mut inline_rename = app.inline_rename.take();
        for item in visible_miller {
            let (row_idx, ry) = match item {
                MillerItem::Header { group, collapsed, y } => {
                    draw_date_group_header(app, gfx, col_rect, 12.0, col_rect.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                    continue;
                }
                MillerItem::Entry { row_idx, y } => (row_idx, col_rect.y + y - scroll_y),
            };
            let entry = &entries[row_idx];
            ensure_icon_for_entry(app, entry, false);
            let row_r = Rect::new(col_rect.x + 6.0, ry, col_rect.w - 12.0, row_h - 2.0);
            let is_sel = sel_idx == Some(row_idx) || app.panes[pane_idx].selected.contains(&entry.path);
            let is_hov = ui_hovered(app, row_r);
            let is_press = ui_pressed(app, row_r);
            let drag_active = active_drag_info(app).is_some();
            let is_drop_dir = is_drag_drop_target(app, row_r, &entry.path, entry.is_dir);
            if is_drop_dir {
                gfx.fill_rounded_rect(row_r, 6.0, pal.selection_fill);
                gfx.stroke_rounded_rect(row_r, 6.0, pal.border_focus, 1.2);
            } else if is_sel {
                gfx.fill_rounded_rect(row_r, 6.0, pal.bg_selected);
            } else if is_press && !drag_active {
                gfx.fill_rounded_rect(row_r, 6.0, pal.bg_pressed);
            } else if is_hov && !drag_active {
                gfx.fill_rounded_rect(row_r, 6.0, pal.bg_hover);
            }

            let cut_a = entry_cut_alpha(app, &entry.path);
            let icon_r = Rect::new(row_r.x + 6.0, row_r.y, 16.0, row_r.h);
            draw_entry_icon(app, gfx, entry, icon_r, 16.0, pal);

            let sb_pad = if col_scrollable { 10.0 } else { 0.0 };
            let right_pad = (if entry.is_dir { 20.0 } else { 8.0 }) + sb_pad;
            let name_r = Rect::new(row_r.x + 26.0, row_r.y, (row_r.w - 26.0 - right_pad).max(20.0), row_r.h);
            let renaming_here = inline_rename
                .as_ref()
                .map(|ir| ir.pane_id == pane_idx && ir.path == entry.path)
                .unwrap_or(false);
            let miller_label = display_entry_name(entry, app.show_extensions, false);
            if renaming_here {
                let box_r = Rect::new(name_r.x - 4.0, row_r.y + 2.0, name_r.w + 8.0, (row_r.h - 4.0).max(18.0));
                if let Some(ref mut ir) = inline_rename {
                    draw_inline_rename_box(gfx, box_r, name_r, FontKey::Ui125, ir, pal);
                }
            } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
                draw_inline_batch_preview(gfx, name_r, FontKey::Ui125, &prev, false, pal);
            } else {
                gfx.draw_text(
                    miller_label,
                    name_r,
                    FontKey::Ui125,
                    dim_entry_color(if is_sel { pal.text_primary } else { pal.text_body }, cut_a),
                    TextAlign::Left,
                );
            }
            if entry.is_dir {
                gfx.draw_text(
                    theme::icons::CHEVRON_RIGHT,
                    Rect::new(row_r.x + row_r.w - 18.0 - sb_pad, row_r.y, 14.0, row_r.h),
                    FontKey::Icon10,
                    dim_entry_color(if is_sel { pal.text_body } else { pal.text_dim }, cut_a),
                    TextAlign::Center,
                );
            }
            let hy0 = row_r.y.max(col_rect.y);
            let hy1 = (row_r.y + row_r.h).min(col_rect.y + col_rect.h);
            let hx0 = row_r.x.max(rect.x);
            let hx1 = (row_r.x + row_r.w).min(rect.x + rect.w);
            if hy1 > hy0 && hx1 > hx0 {
                push_hit(
                    app,
                    Rect::new(hx0, hy0, hx1 - hx0, hy1 - hy0),
                    HitAction::MillerRow {
                        pane_id: pane_idx,
                        col_idx,
                        row_idx,
                    },
                    CursorKind::Pointer,
                    None,
                );
            }
        }
        app.panes[pane_idx].miller_cols[col_idx].entries = entries;
        app.inline_rename = inline_rename;
        gfx.pop_clip();
        if active_drag_info(app).is_none() {
            draw_scrollbar_interactive(app, gfx, col_rect, col_content_h, scroll_y, Some(ScrollTarget::MillerCol(pane_idx, col_idx)), pal);
        }
    }
    if max_sx > 1.0 {
        draw_hscrollbar_interactive(app, gfx, rect, total_w, sx, ScrollTarget::MillerHoriz(pane_idx), pal);
    }
}

fn draw_preview_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pal: &Palette) {
    gfx.draw_line(rect.x, rect.y, rect.x, rect.y + rect.h, pal.border_subtle, 1.0);
    gfx.push_clip(rect);

    let entry = {
        let pane = app.active_pane();
        pane.primary_selected
            .as_ref()
            .and_then(|sel| pane.visible_entries.iter().find(|e| &e.path == sel))
            .cloned()
    };

    let Some(ref e) = entry else {
        let mid_y = rect.y + rect.h * 0.5 - 24.0;
        gfx.draw_text(theme::icons::PREVIEW, Rect::new(rect.x, mid_y, rect.w, 32.0), FontKey::Icon22, pal.text_dim, TextAlign::Center);
        gfx.draw_text("Select an item to preview", Rect::new(rect.x + 16.0, mid_y + 32.0, rect.w - 32.0, 20.0), FontKey::Ui12, pal.text_dim, TextAlign::Center);
        gfx.pop_clip();
        return;
    };

    ensure_icon_for_entry_px(app, e, 256);

    let pad = 20.0;
    let inner_w = (rect.w - pad * 2.0).max(80.0);
    let mut y = rect.y + 18.0;

    let git_file_info = if app.active_pane().git_mode {
        app.active_pane().git.as_ref().and_then(|g| {
            g.statuses.get(&e.path).copied().map(|st| {
                let is_staged = g.staged_paths.contains(&e.path);
                let is_unstaged = g.unstaged_paths.contains(&e.path);
                (st, is_staged, is_unstaged)
            })
        })
    } else {
        None
    };
    let show_diff_view = !e.is_dir && git_file_info.is_some() && app.preview.show_git_diff;

    if let Some((st, is_staged, is_unstaged)) = git_file_info.filter(|_| !e.is_dir) {
        let staged_only = is_staged && !is_unstaged;
        let diff_active = app.preview.show_git_diff;
        let r_diff = Rect::new(rect.x + pad, y, 42.0, 22.0);
        let r_file = Rect::new(r_diff.x + 44.0, y, 40.0, 22.0);
        let h_diff = ui_hovered(app, r_diff);
        let p_diff = ui_pressed(app, r_diff);
        let h_file = ui_hovered(app, r_file);
        let p_file = ui_pressed(app, r_file);
        if let Some(bg) = interactive_bg(h_diff, p_diff, diff_active, false, pal) {
            gfx.fill_rounded_rect(r_diff, 5.0, bg);
        }
        if let Some(bg) = interactive_bg(h_file, p_file, !diff_active, false, pal) {
            gfx.fill_rounded_rect(r_file, 5.0, bg);
        }
        gfx.draw_text("Diff", r_diff, FontKey::Ui115, if diff_active || h_diff || p_diff { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
        gfx.draw_text("File", r_file, FontKey::Ui115, if !diff_active || h_file || p_file { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
        push_hit(app, r_diff, HitAction::PreviewToggleDiff(true), CursorKind::Pointer, None);
        push_hit(app, r_file, HitAction::PreviewToggleDiff(false), CursorKind::Pointer, None);

        let mut rx = rect.x + rect.w - pad;
        if is_unstaged && st != GitFileState::Untracked {
            let dw = 54.0;
            let dr = Rect::new(rx - dw, y, dw, 22.0);
            let dh = ui_hovered(app, dr);
            let dp = ui_pressed(app, dr);
            if let Some(bg) = interactive_bg(dh, dp, false, true, pal) {
                gfx.fill_rounded_rect(dr, 5.0, bg);
            }
            gfx.draw_text("Discard", dr, FontKey::Ui115, if dh || dp { theme::ACCENT_RED } else { pal.text_muted }, TextAlign::Center);
            push_hit(app, dr, HitAction::GitDiscardPaths(vec![e.path.clone()]), CursorKind::Pointer, Some("Discard tracked changes"));
            rx -= dw + 4.0;
        }
        let act_lbl = if staged_only { "Unstage" } else { "Stage" };
        let act_w = if staged_only { 54.0 } else { 46.0 };
        let ar = Rect::new(rx - act_w, y, act_w, 22.0);
        let ah = ui_hovered(app, ar);
        let ap = ui_pressed(app, ar);
        if let Some(bg) = interactive_bg(ah, ap, false, false, pal) {
            gfx.fill_rounded_rect(ar, 5.0, bg);
        }
        gfx.draw_text(
            act_lbl,
            ar,
            FontKey::Ui115,
            if staged_only { theme::ACCENT_AMBER } else { theme::ACCENT_GREEN },
            TextAlign::Center,
        );
        let act = if staged_only {
            HitAction::GitUnstagePaths(vec![e.path.clone()])
        } else {
            HitAction::GitStagePaths(vec![e.path.clone()])
        };
        push_hit(app, ar, act, CursorKind::Pointer, None);
        y += 28.0;
    }

    let is_pdf_file = !show_diff_view
        && e.cloud_state != crate::fs::CloudSyncState::OnlineOnly
        && e.path
            .extension()
            .and_then(|ex| ex.to_str())
            .map(|ex| ex.eq_ignore_ascii_case("pdf"))
            .unwrap_or(false);

    if is_pdf_file {
        let pdf_doc = match app.preview.data.as_ref() {
            Some(QuickPreviewData::Pdf { path, page_count, preview_limit, page_aspects }) if path == &e.path => {
                Some((path.clone(), *page_count, *preview_limit, page_aspects.clone()))
            }
            _ => None,
        };
        let page_count = pdf_doc.as_ref().map(|d| d.1).unwrap_or(0);
        let preview_limit = pdf_doc.as_ref().map(|d| d.2).unwrap_or(0).min(page_count);
        let is_truncated = preview_limit > 0 && preview_limit < page_count;
        let page_aspects = pdf_doc.as_ref().map(|d| d.3.as_slice()).unwrap_or(&[]);

        let est_header_h = if app.show_tags { 146.0 } else { 114.0 };
        let view_h_est = (rect.h - (y + est_header_h)).max(80.0);
        let page_w = (rect.w - 32.0 - 8.0).max(80.0);
        let page_gap = 10.0;

        let mut page_rects: Vec<(u32, f32, f32)> = Vec::with_capacity(preview_limit as usize);
        let mut total_pages_h = 10.0_f32;
        for i in 0..preview_limit {
            let asp = page_aspects.get(i as usize).copied().unwrap_or(0.77);
            let ph = (page_w / asp).clamp(64.0, 560.0);
            page_rects.push((i, total_pages_h, ph));
            total_pages_h += ph + page_gap;
        }
        let notice_y = total_pages_h;
        let notice_h = 54.0;
        if is_truncated {
            total_pages_h += notice_h + 12.0;
        } else if preview_limit > 0 {
            total_pages_h += 4.0;
        }
        let scroll_est = app.preview.pdf_scroll_y.clamp(0.0, (total_pages_h - view_h_est).max(0.0));

        let current_page = page_rects
            .iter()
            .find(|&&(_, py, ph)| py + ph > scroll_est + view_h_est * 0.25)
            .or_else(|| page_rects.last())
            .map(|&(idx, _, _)| idx)
            .unwrap_or(0);

        let page_badge = if page_count > 0 {
            if is_truncated {
                Some(format!("{} / {} ({})", current_page + 1, preview_limit, page_count))
            } else {
                Some(format!("{} / {}", current_page + 1, page_count))
            }
        } else {
            None
        };

        draw_preview_info_block(app, gfx, rect, e, pad, inner_w, &mut y, page_badge.as_deref(), pal);
        gfx.draw_line(rect.x, y, rect.x + rect.w, y, pal.border_subtle, 1.0);

        let view_r = Rect::new(rect.x, y + 1.0, rect.w, (rect.y + rect.h - y - 1.0).max(60.0));
        if page_count == 0 {
            let empty_box = Rect::new(view_r.x + pad, view_r.y + 24.0, inner_w, 120.0);
            draw_entry_icon_px(app, gfx, e, empty_box, 72.0, 256, pal);
            let msg = if app.preview.data.is_some() { "Preview unavailable" } else { "Loading PDF..." };
            gfx.draw_text(
                msg,
                Rect::new(view_r.x + pad, empty_box.y + 104.0, inner_w, 20.0),
                FontKey::Ui12,
                pal.text_dim,
                TextAlign::Center,
            );
            gfx.pop_clip();
            return;
        }

        let max_scroll = (total_pages_h - view_r.h).max(0.0);
        app.preview.pdf_max_scroll = max_scroll;
        app.preview.pdf_scroll_y = app.preview.pdf_scroll_y.clamp(0.0, max_scroll);
        app.preview.pdf_target_scroll_y = app.preview.pdf_target_scroll_y.clamp(0.0, max_scroll);
        let scroll_y = app.preview.pdf_scroll_y;
        let gen_id = app.preview.gen_id;
        let pdf_path = pdf_doc.as_ref().map(|d| d.0.clone()).unwrap_or_else(|| e.path.clone());

        gfx.push_clip(view_r);
        let mut first_vis: Option<u32> = None;
        let mut last_vis: u32 = 0;

        for &(page_idx, rel_y, ph) in &page_rects {
            let screen_y = view_r.y + rel_y - scroll_y;
            if screen_y + ph < view_r.y - ph * 0.5 {
                continue;
            }
            if screen_y > view_r.y + view_r.h + ph * 1.2 {
                break;
            }
            let in_view = screen_y + ph >= view_r.y && screen_y <= view_r.y + view_r.h;
            if in_view {
                if first_vis.is_none() {
                    first_vis = Some(page_idx);
                }
                last_vis = page_idx;
            }

            if in_view {
                let page_r = Rect::new(view_r.x + 16.0, screen_y, page_w, ph);
                if let Some(bmp) = app.preview.pdf_pages.get(&page_idx) {
                    gfx.fill_rounded_rect(Rect::new(page_r.x - 1.0, page_r.y - 1.0, page_r.w + 2.0, page_r.h + 2.0), 4.0, pal.border_subtle);
                    gfx.draw_bitmap(bmp, page_r, 1.0);
                } else {
                    gfx.fill_rounded_rect(page_r, 4.0, pal.bg_grid_card);
                    gfx.stroke_rounded_rect(page_r, 4.0, pal.border_subtle, 1.0);
                    gfx.draw_text(&format!("Page {}", page_idx + 1), page_r, FontKey::Ui115, pal.text_dim, TextAlign::Center);
                }
            }

            if !app.preview.pdf_pages.contains_key(&page_idx) && app.preview.pdf_requested.insert(page_idx) {
                app.fs.request_pdf_page(gen_id, pdf_path.clone(), page_idx);
            }
        }

        if is_truncated {
            let ny = view_r.y + notice_y - scroll_y;
            if ny + notice_h >= view_r.y && ny <= view_r.y + view_r.h {
                let card = Rect::new(view_r.x + 16.0, ny, page_w, notice_h);
                gfx.draw_text(
                    "File too large for full preview",
                    Rect::new(card.x + 8.0, card.y + 8.0, card.w - 16.0, 16.0),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Center,
                );
                gfx.draw_text(
                    &format!("Showing first {preview_limit} of {page_count} pages"),
                    Rect::new(card.x + 8.0, card.y + 26.0, card.w - 16.0, 16.0),
                    FontKey::Ui11,
                    pal.text_dim,
                    TextAlign::Center,
                );
            }
        }
        gfx.pop_clip();

        while app.preview.pdf_pages.len() > 24 {
            let anchor = first_vis.unwrap_or(last_vis);
            if let Some(&furthest) = app
                .preview
                .pdf_pages
                .keys()
                .max_by_key(|&&k| k.abs_diff(anchor))
            {
                app.preview.pdf_pages.remove(&furthest);
                app.preview.pdf_requested.remove(&furthest);
            } else {
                break;
            }
        }

        draw_scrollbar_interactive(app, gfx, view_r, total_pages_h, scroll_y, Some(ScrollTarget::PreviewPdf), pal);
        gfx.pop_clip();
        return;
    }

    if show_diff_view {
        let diff_info = app
            .preview
            .git_diff
            .as_ref()
            .filter(|(p, _, _)| p == &e.path)
            .map(|(p, st, lines)| (p.clone(), *st, lines.clone()));
        match diff_info {
            Some((diff_path, diff_staged, lines)) if !lines.is_empty() => {
                let extra_hash = if e.is_dir { 0.0 } else { 24.0 };
                let preview_git_opt = app.active_pane().git.as_ref().map(|g| {
                    let badge = g
                        .statuses
                        .get(&e.path)
                        .copied()
                        .unwrap_or(crate::git::GitFileState::Modified);
                    (g.root.clone(), badge)
                });
                let card_key = format!("preview:{}", e.path.to_string_lossy());
                let sel_patch = app.diff_selection_patch_info(&card_key);
                let is_conflict = preview_git_opt.as_ref().is_some_and(|(_, b)| *b == crate::git::GitFileState::Conflict);
                let show_action_bar = is_conflict || sel_patch.is_some();
                let bar_reserve = if show_action_bar { 28.0 } else { 0.0 };

                if show_action_bar {
                    if let Some((ref repo_root, _)) = preview_git_opt {
                        let bar_r = Rect::new(rect.x + pad, y, inner_w, 24.0);
                        let mut bx = bar_r.x;
                        let draw_bar_btn = |app: &mut VelumApp, lbl: &str, primary: bool, danger: bool, act: HitAction, x_cur: &mut f32| {
                            let w = gfx.measure_text(lbl, FontKey::Ui11) + 14.0;
                            if *x_cur + w > bar_r.x + bar_r.w {
                                return;
                            }
                            let br = Rect::new(*x_cur, bar_r.y, w, 22.0);
                            let h = ui_hovered(app, br);
                            let p = ui_pressed(app, br);
                            if primary {
                                let (bg, fg) = primary_btn_colors(h, p, pal);
                                gfx.fill_rounded_rect(br, 5.0, bg);
                                gfx.draw_text(lbl, br, FontKey::Ui11, fg, TextAlign::Center);
                            } else {
                                gfx.fill_rounded_rect(
                                    br,
                                    5.0,
                                    if p { pal.bg_pressed } else if h { pal.bg_selected } else { pal.bg_hover },
                                );
                                gfx.stroke_rounded_rect(br, 5.0, pal.border_subtle, 1.0);
                                let tc = if danger && (h || p) {
                                    theme::ACCENT_RED
                                } else if h || p {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                };
                                gfx.draw_text(lbl, br, FontKey::Ui11, tc, TextAlign::Center);
                            }
                            push_hit(app, br, act, CursorKind::Pointer, None);
                            *x_cur += w + 5.0;
                        };
                        if is_conflict {
                            draw_bar_btn(
                                app,
                                "Resolve…",
                                true,
                                false,
                                HitAction::GitOpenConflictModal {
                                    repo_root: repo_root.clone(),
                                    path: Some(e.path.clone()),
                                },
                                &mut bx,
                            );
                            draw_bar_btn(
                                app,
                                "Ours",
                                false,
                                false,
                                HitAction::GitResolveFileChoice {
                                    repo_root: repo_root.clone(),
                                    path: e.path.clone(),
                                    choice: crate::git::ConflictChoice::Ours,
                                },
                                &mut bx,
                            );
                            draw_bar_btn(
                                app,
                                "Theirs",
                                false,
                                false,
                                HitAction::GitResolveFileChoice {
                                    repo_root: repo_root.clone(),
                                    path: e.path.clone(),
                                    choice: crate::git::ConflictChoice::Theirs,
                                },
                                &mut bx,
                            );
                        } else if let Some((_, _, sel_staged, sel_count, _)) = sel_patch {
                            if sel_staged {
                                let lbl = format!("Unstage {sel_count} ln");
                                draw_bar_btn(
                                    app,
                                    &lbl,
                                    true,
                                    false,
                                    HitAction::GitApplySelectedDiffLines {
                                        card_key: card_key.clone(),
                                        op: crate::git::DiffPatchOp::Unstage,
                                    },
                                    &mut bx,
                                );
                            } else {
                                let sl = format!("Stage {sel_count} ln");
                                draw_bar_btn(
                                    app,
                                    &sl,
                                    true,
                                    false,
                                    HitAction::GitApplySelectedDiffLines {
                                        card_key: card_key.clone(),
                                        op: crate::git::DiffPatchOp::Stage,
                                    },
                                    &mut bx,
                                );
                                let dl = format!("Discard {sel_count} ln");
                                draw_bar_btn(
                                    app,
                                    &dl,
                                    false,
                                    true,
                                    HitAction::GitApplySelectedDiffLines {
                                        card_key: card_key.clone(),
                                        op: crate::git::DiffPatchOp::Discard,
                                    },
                                    &mut bx,
                                );
                            }
                        }
                        y += bar_reserve;
                    }
                }

                let info_reserve = (if app.show_tags { 142.0 } else { 112.0 }) + extra_hash;
                let avail_h = (rect.y + rect.h - y - info_reserve).clamp(84.0, 420.0);
                let total_h = zed_diff_height(&lines, true);
                let box_h = total_h.min(avail_h).max(60.0);
                let diff_max = (total_h - box_h).max(0.0);
                app.preview.diff_max_scroll = diff_max;
                app.preview.diff_scroll_y = app.preview.diff_scroll_y.clamp(0.0, diff_max);
                app.preview.diff_target_scroll_y = app.preview.diff_target_scroll_y.clamp(0.0, diff_max);
                let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
                gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
                let p_ctx = preview_git_opt.as_ref().map(|(rr, badge)| DiffPatchCtx {
                    repo_root: rr,
                    path: &diff_path,
                    badge: *badge,
                    default_staged: diff_staged,
                    compact_hunk_btns: true,
                });
                draw_zed_diff_rows(app, gfx, box_r, box_r, 7.0, Some(&card_key), &lines, app.preview.diff_scroll_y, true, p_ctx, pal);
                gfx.mask_rounded_corners(box_r, 8.0, pal.bg_main);
                gfx.stroke_rounded_rect(box_r, 8.0, pal.border_subtle, 1.0);
                draw_scrollbar_interactive(app, gfx, box_r, total_h, app.preview.diff_scroll_y, Some(ScrollTarget::PreviewDiff), pal);
                y += box_h + 14.0;
            }
            Some(_) => {
                app.preview.diff_max_scroll = 0.0;
                let box_r = Rect::new(rect.x + pad, y, inner_w, 46.0);
                gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
                gfx.draw_text("No textual diff", box_r, FontKey::Ui115, pal.text_dim, TextAlign::Center);
                y += 62.0;
            }
            None => {
                app.preview.diff_max_scroll = 0.0;
                let box_r = Rect::new(rect.x + pad, y, inner_w, 46.0);
                gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
                gfx.draw_text("Loading diff...", box_r, FontKey::Ui115, pal.text_dim, TextAlign::Center);
                y += 62.0;
            }
        }
        draw_preview_info_block(app, gfx, rect, e, pad, inner_w, &mut y, None, pal);
        gfx.pop_clip();
        return;
    }

    if !e.is_dir && !show_diff_view {
        let is_md = e.ext == "md" || e.ext == "markdown";
        let is_txt_or_hex = matches!(
            app.preview.data.as_ref(),
            Some(QuickPreviewData::Text { .. } | QuickPreviewData::Hex { .. })
        );
        let has_git_repo = app.active_pane().git.is_some();
        if is_md || is_txt_or_hex || has_git_repo {
            let mut px = rect.x + pad;
            if is_md {
                let raw_on = app.preview.markdown_raw;
                let r = Rect::new(px, y, 64.0, 22.0);
                let hov = ui_hovered(app, r);
                if raw_on {
                    gfx.fill_rounded_rect(r, 5.0, pal.bg_selected);
                } else if hov {
                    gfx.fill_rounded_rect(r, 5.0, pal.bg_hover);
                }
                gfx.draw_text(if raw_on { "Raw" } else { "Markdown" }, r, FontKey::Ui11, if raw_on || hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                push_hit(app, r, HitAction::PreviewToggleMarkdownRaw, CursorKind::Pointer, Some("Toggle Raw / Formatted Markdown"));
                px += 68.0;
            }
            if is_txt_or_hex {
                let hex_on = app.preview.hex_mode;
                let r = Rect::new(px, y, 42.0, 22.0);
                let hov = ui_hovered(app, r);
                if hex_on {
                    gfx.fill_rounded_rect(r, 5.0, pal.bg_selected);
                } else if hov {
                    gfx.fill_rounded_rect(r, 5.0, pal.bg_hover);
                }
                gfx.draw_text("Hex", r, FontKey::Ui11, if hex_on || hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                push_hit(app, r, HitAction::PreviewToggleHex, CursorKind::Pointer, Some("Toggle Hex dump view"));
                px += 46.0;
            }
            if has_git_repo {
                let bl_on = app.preview.show_blame;
                let r = Rect::new(px, y, 48.0, 22.0);
                let hov = ui_hovered(app, r);
                if bl_on {
                    gfx.fill_rounded_rect(r, 5.0, pal.bg_selected);
                } else if hov {
                    gfx.fill_rounded_rect(r, 5.0, pal.bg_hover);
                }
                gfx.draw_text("Blame", r, FontKey::Ui11, if bl_on || hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                push_hit(app, r, HitAction::PreviewToggleBlame, CursorKind::Pointer, Some("Toggle Git Blame"));
                px += 52.0;
            }
            let _ = px;
            y += 26.0;
        }
    }

    if app.preview.show_blame && !e.is_dir && !show_diff_view && app.active_pane().git.is_some() {
        let box_h = (rect.y + rect.h - y - 130.0).clamp(100.0, 320.0);
        let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
        gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
        if app.preview.blame_loading {
            gfx.draw_text("Loading blame...", box_r, FontKey::Ui12, pal.text_muted, TextAlign::Center);
        } else if app.preview.blame_lines.is_empty() {
            gfx.draw_text("No blame information", box_r, FontKey::Ui12, pal.text_dim, TextAlign::Center);
        } else {
            let total_h = app.preview.blame_lines.len() as f32 * 16.0 + 16.0;
            let max_sc = (total_h - box_h).max(0.0);
            app.preview.diff_max_scroll = max_sc;
            app.preview.diff_scroll_y = app.preview.diff_scroll_y.clamp(0.0, max_sc);
            app.preview.diff_target_scroll_y = app.preview.diff_target_scroll_y.clamp(0.0, max_sc);
            let sy = app.preview.diff_scroll_y;
            let clip_r = box_r.inset(8.0, 8.0);
            gfx.push_clip(clip_r);
            let mut ly = box_r.y + 8.0 - sy;
            for bl in &app.preview.blame_lines {
                if ly + 16.0 >= clip_r.y && ly <= clip_r.y + clip_r.h {
                    let meta = format!("{} {}", &bl.short_sha, bl.author);
                    gfx.draw_text(&meta, Rect::new(clip_r.x, ly, 118.0, 15.0), FontKey::Mono11, theme::ACCENT_CYAN, TextAlign::Left);
                    gfx.draw_text(&bl.text, Rect::new(clip_r.x + 122.0, ly, (clip_r.w - 122.0).max(20.0), 15.0), FontKey::Mono11, pal.text_secondary, TextAlign::Left);
                }
                ly += 16.0;
            }
            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, box_r, total_h, sy, Some(ScrollTarget::PreviewDiff), pal);
        }
        y += box_h + 14.0;
        draw_preview_info_block(app, gfx, rect, e, pad, inner_w, &mut y, None, pal);
        gfx.pop_clip();
        return;
    }

    match app.preview.data.as_ref() {
        Some(QuickPreviewData::Svg { .. }) => {
            let box_h = 188.0;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            if let Some(ref bmp) = app.preview.svg_bitmap {
                draw_bitmap_fit(gfx, bmp, box_r, 1.0);
            } else {
                draw_entry_icon_px(app, gfx, e, box_r, 84.0, 256, pal);
            }
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::AnimatedGif { width, height, .. }) => {
            let box_h = 188.0;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            if let Some((bmp, _)) = app.preview.gif_frames.get(app.preview.gif_frame_idx) {
                draw_bitmap_fit(gfx, bmp, box_r, 1.0);
            } else {
                draw_entry_icon_px(app, gfx, e, box_r, 84.0, 256, pal);
            }
            y += box_h + 4.0;
            let meta = format!("Animated GIF · {}×{} · {} frames", width, height, app.preview.gif_frames.len());
            gfx.draw_text(&meta, Rect::new(rect.x + pad, y, inner_w, 16.0), FontKey::Ui11, pal.text_dim, TextAlign::Center);
            y += 20.0;
        }
        Some(QuickPreviewData::Font { font_label, .. }) => {
            let box_h = 144.0;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            if let Some(ref bmp) = app.preview.font_bitmap {
                draw_bitmap_fit(gfx, bmp, box_r.inset(8.0, 8.0), 1.0);
            }
            y += box_h + 4.0;
            gfx.draw_text(font_label, Rect::new(rect.x + pad, y, inner_w, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Center);
            y += 20.0;
        }
        Some(QuickPreviewData::Hex { bytes, .. }) => {
            let row_cnt = (bytes.len() + 15) / 16;
            let total_h = row_cnt.max(1) as f32 * 16.0 + 18.0;
            let box_h = total_h.min((rect.y + rect.h - y - 140.0).clamp(90.0, 280.0)).max(60.0);
            let max_sc = (total_h - box_h).max(0.0);
            app.preview.diff_max_scroll = max_sc;
            app.preview.diff_scroll_y = app.preview.diff_scroll_y.clamp(0.0, max_sc);
            app.preview.diff_target_scroll_y = app.preview.diff_target_scroll_y.clamp(0.0, max_sc);
            let sy = app.preview.diff_scroll_y;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            let clip_r = box_r.inset(10.0, 8.0);
            gfx.push_clip(clip_r);
            let mut ly = box_r.y + 8.0 - sy;
            for (row_i, chunk) in bytes.chunks(16).enumerate() {
                if ly + 16.0 >= clip_r.y && ly <= clip_r.y + clip_r.h {
                    let mut hex_str = format!("{:04X}  ", row_i * 16);
                    for (j, b) in chunk.iter().enumerate() {
                        if j == 8 {
                            hex_str.push(' ');
                        }
                        hex_str.push_str(&format!("{b:02X} "));
                    }
                    let ascii: String = chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect();
                    let line = format!("{hex_str:<42} {ascii}");
                    gfx.draw_text(&line, Rect::new(clip_r.x, ly, clip_r.w, 15.0), FontKey::Mono11, pal.text_secondary, TextAlign::Left);
                }
                ly += 16.0;
            }
            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, box_r, total_h, sy, Some(ScrollTarget::PreviewDiff), pal);
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::Media { kind, duration_ms, width, height, bitrate_bps, .. }) => {
            let dur_v = *duration_ms;
            let dims = (*width, *height);
            let br_v = *bitrate_bps;
            let is_audio = *kind == crate::fs::FileKind::Audio;
            let box_h = if is_audio { 92.0 } else { 116.0 };
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            if is_audio {
                let play_r = Rect::new(box_r.x + 12.0, box_r.y + 14.0, 32.0, 32.0);
                let hov = ui_hovered(app, play_r);
                gfx.fill_rounded_rect(play_r, 16.0, if hov { pal.bg_selected } else { pal.bg_hover });
                draw_transfer_pause_glyph(gfx, play_r, !app.preview.audio_playing, pal.text_primary);
                push_hit(app, play_r, HitAction::AudioTogglePlayPause, CursorKind::Pointer, Some("Play / Pause audio preview"));

                let tot = app.preview.audio_total_ms.max(dur_v.unwrap_or(0)).max(1);
                let pos = app.preview.audio_pos_ms.min(tot);
                let fmt_t = |ms: u64| format!("{}:{:02}", (ms / 1000) / 60, (ms / 1000) % 60);
                let t_lbl = format!("{} / {}", fmt_t(pos), fmt_t(tot));
                gfx.draw_text(&t_lbl, Rect::new(play_r.x + 42.0, box_r.y + 12.0, box_r.w - 64.0, 18.0), FontKey::Mono11, pal.text_primary, TextAlign::Left);
                let track = Rect::new(play_r.x + 42.0, box_r.y + 34.0, (box_r.w - 64.0).max(20.0), 4.0);
                gfx.fill_rounded_rect(track, 2.0, pal.border_subtle);
                let fill_w = track.w * (pos as f32 / tot as f32).clamp(0.0, 1.0);
                if fill_w > 1.0 {
                    gfx.fill_rounded_rect(Rect::new(track.x, track.y, fill_w, track.h), 2.0, theme::ACCENT_CYAN);
                }
                if let Some(br) = br_v {
                    gfx.draw_text(&format!("{} kbps", br / 1000), Rect::new(box_r.x + 12.0, box_r.y + 60.0, box_r.w - 24.0, 16.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);
                }
            } else {
                draw_entry_icon_px(app, gfx, e, Rect::new(box_r.x, box_r.y + 6.0, box_r.w, 66.0), 56.0, 256, pal);
                let mut parts = Vec::new();
                if let (Some(w), Some(h)) = dims {
                    parts.push(format!("{w}×{h}"));
                }
                if let Some(ms) = dur_v {
                    parts.push(format!("{}:{:02}", (ms / 1000) / 60, (ms / 1000) % 60));
                }
                if let Some(br) = br_v {
                    parts.push(format!("{} kbps", br / 1000));
                }
                let lbl = if parts.is_empty() { "Media file".into() } else { parts.join(" · ") };
                gfx.draw_text(&lbl, Rect::new(box_r.x + 10.0, box_r.y + 82.0, box_r.w - 20.0, 18.0), FontKey::Ui115, pal.text_muted, TextAlign::Center);
            }
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::Image { path, .. }) => {
            let box_h = 188.0;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            if let Some((ref bmp_path, ref bmp)) = app.preview.image_bmp {
                if bmp_path == path {
                    let (bw, bh) = Renderer::bitmap_size(bmp);
                    let scale = (box_r.w / bw.max(1.0)).min(box_r.h / bh.max(1.0)).min(1.0);
                    let dw = bw * scale;
                    let dh = bh * scale;
                    let dst = Rect::new(
                        box_r.x + (box_r.w - dw) * 0.5,
                        box_r.y + (box_r.h - dh) * 0.5,
                        dw,
                        dh,
                    );
                    gfx.draw_bitmap(bmp, dst, 1.0);
                }
            } else {
                draw_entry_icon_px(app, gfx, e, box_r, 84.0, 256, pal);
            }
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::Text { lines, .. }) => {
            let line_count = lines.len();
            let total_h = line_count.max(2) as f32 * 15.5 + 20.0;
            let extra_hash = if e.is_dir { 0.0 } else { 24.0 };
            let info_reserve = (if app.show_tags { 142.0 } else { 112.0 }) + extra_hash;
            let max_box_h = (rect.y + rect.h - y - info_reserve).clamp(80.0, 260.0);
            let box_h = total_h.min(max_box_h).max(52.0);
            let max_sc = (total_h - box_h).max(0.0);
            app.preview.diff_max_scroll = max_sc;
            app.preview.diff_scroll_y = app.preview.diff_scroll_y.clamp(0.0, max_sc);
            app.preview.diff_target_scroll_y = app.preview.diff_target_scroll_y.clamp(0.0, max_sc);
            let sy = app.preview.diff_scroll_y;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            let clip_r = box_r.inset(12.0, 10.0);
            gfx.push_clip(clip_r);
            let mut ly = box_r.y + 10.0 - sy;
            if let Some(QuickPreviewData::Text { ref lines, .. }) = app.preview.data {
                let render_md = !app.preview.markdown_raw && (e.ext == "md" || e.ext == "markdown");
                for line in lines.iter() {
                    if ly + 15.5 >= clip_r.y && ly <= clip_r.y + clip_r.h {
                        let (fk, col, indent) = if render_md {
                            if line.starts_with("# ") || line.starts_with("## ") || line.starts_with("### ") {
                                (FontKey::Ui125Semi, pal.text_primary, 0.0)
                            } else if line.starts_with("- ") || line.starts_with("* ") {
                                (FontKey::Ui12, theme::ACCENT_CYAN, 6.0)
                            } else if line.starts_with("```") {
                                (FontKey::Mono11, pal.text_dim, 0.0)
                            } else {
                                (FontKey::Ui115, pal.text_secondary, 0.0)
                            }
                        } else {
                            (FontKey::Mono11, pal.text_secondary, 0.0)
                        };
                        gfx.draw_text(
                            line,
                            Rect::new(box_r.x + 12.0 + indent, ly, (box_r.w - 24.0 - indent).max(16.0), 15.0),
                            fk,
                            col,
                            TextAlign::Left,
                        );
                    }
                    ly += 15.5;
                }
            }
            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, box_r, total_h, sy, Some(ScrollTarget::PreviewDiff), pal);
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::Archive { entries, .. }) => {
            let entry_count = entries.len();
            let total_h = entry_count.max(1) as f32 * 16.0 + 20.0;
            let info_reserve = if app.show_tags { 142.0 } else { 112.0 };
            let max_box_h = (rect.y + rect.h - y - info_reserve).clamp(80.0, 260.0);
            let box_h = total_h.min(max_box_h).max(40.0);
            let max_sc = (total_h - box_h).max(0.0);
            app.preview.diff_max_scroll = max_sc;
            app.preview.diff_scroll_y = app.preview.diff_scroll_y.clamp(0.0, max_sc);
            app.preview.diff_target_scroll_y = app.preview.diff_target_scroll_y.clamp(0.0, max_sc);
            let sy = app.preview.diff_scroll_y;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            let clip_r = box_r.inset(12.0, 10.0);
            gfx.push_clip(clip_r);
            let mut ly = box_r.y + 10.0 - sy;
            if let Some(QuickPreviewData::Archive { ref entries, .. }) = app.preview.data {
                for ze in entries.iter() {
                    if ly + 16.0 >= clip_r.y && ly <= clip_r.y + clip_r.h {
                        gfx.draw_text(
                            &ze.name,
                            Rect::new(box_r.x + 12.0, ly, box_r.w - 76.0, 15.0),
                            FontKey::Ui115,
                            pal.text_secondary,
                            TextAlign::Left,
                        );
                        if app.show_file_sizes && !ze.is_dir {
                            gfx.draw_text(
                                &format_size(ze.uncomp_size),
                                Rect::new(box_r.x + box_r.w - 64.0, ly, 52.0, 15.0),
                                FontKey::Ui11,
                                pal.text_dim,
                                TextAlign::Right,
                            );
                        }
                    }
                    ly += 16.0;
                }
            }
            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, box_r, total_h, sy, Some(ScrollTarget::PreviewDiff), pal);
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::CloudOnlineOnly { path, .. }) => {
            let p_clone = path.clone();
            let icon_stage = Rect::new(rect.x + pad, y + 6.0, inner_w, 82.0);
            draw_entry_icon_px(app, gfx, e, icon_stage, 72.0, 128, pal);
            y += 92.0;
            gfx.draw_text(
                "Available online only",
                Rect::new(rect.x + pad, y, inner_w, 18.0),
                FontKey::Ui115,
                pal.text_muted,
                TextAlign::Center,
            );
            y += 24.0;
            let btn_w = 112.0;
            let btn_r = Rect::new(rect.x + (rect.w - btn_w) * 0.5, y, btn_w, 28.0);
            draw_ui_button_view(app, gfx, btn_r, "Download", UiBtnVariant::Secondary, true, pal);
            push_hit(app, btn_r, HitAction::CtxCloudHydrate(p_clone), CursorKind::Pointer, Some("Download from cloud"));
            y += 42.0;
        }
        _ => {
            let icon_stage = Rect::new(rect.x + pad, y + 6.0, inner_w, 96.0);
            draw_entry_icon_px(app, gfx, e, icon_stage, 88.0, 256, pal);
            y += 114.0;
        }
    }

    draw_preview_info_block(app, gfx, rect, e, pad, inner_w, &mut y, None, pal);
    gfx.pop_clip();
}

fn draw_preview_info_block(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    e: &FileEntry,
    pad: f32,
    inner_w: f32,
    y: &mut f32,
    pdf_page_badge: Option<&str>,
    pal: &Palette,
) {
    let disp_name = display_entry_name(e, app.show_extensions, false);
    gfx.draw_text(
        disp_name,
        Rect::new(rect.x + pad, *y, inner_w, 22.0),
        FontKey::Ui14Semi,
        pal.text_primary,
        TextAlign::Left,
    );
    *y += 23.0;

    let size_part: Option<String> = if !app.show_file_sizes {
        None
    } else if e.is_dir {
        if app.show_folder_sizes {
            app.folder_sizes.get(&e.path).map(|&(bytes, approx)| {
                let fmt = format_size(bytes);
                if approx { format!("{fmt}+") } else { fmt }
            })
        } else {
            None
        }
    } else if !e.size_label.is_empty() {
        Some(e.size_label.clone())
    } else {
        None
    };
    let kind_lbl = if e.is_dir { "Folder" } else { e.kind.label() };
    let sub = match &size_part {
        Some(sz) => format!("{kind_lbl} · {sz}"),
        None => kind_lbl.to_string(),
    };
    if let Some(badge) = pdf_page_badge {
        let bw = gfx.measure_text(badge, FontKey::Ui115) + 12.0;
        gfx.draw_text(&sub, Rect::new(rect.x + pad, *y, (inner_w - bw - 8.0).max(40.0), 18.0), FontKey::Ui12, pal.text_muted, TextAlign::Left);
        gfx.draw_text(badge, Rect::new(rect.x + rect.w - pad - bw, *y, bw, 18.0), FontKey::Ui115, pal.text_secondary, TextAlign::Right);
    } else {
        gfx.draw_text(&sub, Rect::new(rect.x + pad, *y, inner_w, 18.0), FontKey::Ui12, pal.text_muted, TextAlign::Left);
    }
    *y += 24.0;

    if pdf_page_badge.is_none() {
        gfx.draw_line(rect.x + pad, *y, rect.x + rect.w - pad, *y, pal.border_subtle, 1.0);
        *y += 12.0;
    }

    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(QuickPreviewData::Folder { folder_count, file_count, .. }) = app.preview.data.as_ref() {
        rows.push(("Contains", format!("{folder_count} folders, {file_count} files")));
    }
    rows.push(("Modified", display_modified_label(e, app.settings.date_format).into_owned()));
    if e.cloud_state != crate::fs::CloudSyncState::None {
        rows.push(("Status", e.cloud_state.label().to_string()));
    }
    if let Some(parent_name) = e.path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
        if !parent_name.is_empty() {
            rows.push(("Where", parent_name.to_string()));
        }
    }
    if app.active_pane().git_mode {
        if let Some(meta) = app.active_pane().git.as_ref().and_then(|g| g.commits.get(&e.path)) {
            let sha_txt = if meta.rel_time.is_empty() {
                meta.sha.clone()
            } else {
                format!("{} · {}", meta.sha, meta.rel_time)
            };
            rows.push(("Commit", sha_txt));
            rows.push(("Author", meta.author.clone()));
        }
    }

    for (k, v) in rows {
        let row_r = Rect::new(rect.x + pad, *y, inner_w, 20.0);
        gfx.draw_text(k, Rect::new(row_r.x, row_r.y, 72.0, row_r.h), FontKey::Ui115, pal.text_dim, TextAlign::Left);
        gfx.draw_text(&v, Rect::new(row_r.x + 74.0, row_r.y, (row_r.w - 74.0).max(40.0), row_r.h), FontKey::Ui115, pal.text_secondary, TextAlign::Right);
        *y += 21.0;
    }

    if app.show_tags {
        *y += 6.0;
        let mut tx = rect.x + pad;
        gfx.draw_text("Tags", Rect::new(tx, *y, 42.0, 22.0), FontKey::Ui115, pal.text_dim, TextAlign::Left);
        tx += 46.0;
        for &tag in &FileTag::ALL {
            let active = e.tag == Some(tag);
            let pill = Rect::new(tx, *y, 22.0, 22.0);
            if active {
                gfx.fill_rounded_rect(pill, 6.0, pal.bg_nav_active);
                gfx.stroke_rounded_rect(pill, 6.0, tag.color(), 1.0);
            } else if ui_pressed(app, pill) {
                gfx.fill_rounded_rect(pill, 6.0, pal.bg_pressed);
            } else if ui_hovered(app, pill) {
                gfx.fill_rounded_rect(pill, 6.0, pal.bg_hover);
            }
            gfx.fill_rounded_rect(Rect::new(pill.x + 6.0, pill.y + 6.0, 10.0, 10.0), 5.0, tag.color());
            let next_tag = if active { None } else { Some(tag) };
            push_hit(app, pill, HitAction::PreviewSetTag(e.path.clone(), next_tag), CursorKind::Pointer, None);
            tx += 26.0;
        }
        *y += 28.0;
    } else {
        *y += 8.0;
    }
    if let Some(digest) = app.preview.multi_hashes.get(&e.path).cloned() {
        let algo = app.preview.hash_algo;
        let (lbl, val) = match algo {
            crate::app::state::PreviewHashAlgo::Sha256 => ("SHA-256", digest.sha256),
            crate::app::state::PreviewHashAlgo::Sha512 => ("SHA-512", digest.sha512),
            crate::app::state::PreviewHashAlgo::Sha1 => ("SHA-1", digest.sha1),
            crate::app::state::PreviewHashAlgo::Md5 => ("MD5", digest.md5),
            crate::app::state::PreviewHashAlgo::Crc32 => ("CRC32", digest.crc32),
        };
        let row_r = Rect::new(rect.x + pad, *y, inner_w, 22.0);
        let pill_r = Rect::new(row_r.x, row_r.y + 1.0, 58.0, 20.0);
        let hov = ui_hovered(app, pill_r);
        gfx.fill_rounded_rect(pill_r, 4.0, if hov { pal.bg_hover } else { pal.bg_grid_card });
        gfx.draw_text(lbl, pill_r, FontKey::Ui11, if hov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
        push_hit(app, pill_r, HitAction::PreviewCycleHashAlgo, CursorKind::Pointer, Some("Cycle checksum algorithm"));
        gfx.draw_text(&val, Rect::new(row_r.x + 64.0, row_r.y, (row_r.w - 64.0).max(24.0), 22.0), FontKey::Mono11, pal.text_secondary, TextAlign::Right);
        *y += 24.0;
    }
}

fn draw_status_bar(app: &mut VelumApp, gfx: &Renderer, bar: Rect, pal: &Palette) {
    gfx.fill_rect(bar, pal.bg_status_bar);
    gfx.draw_line(bar.x, bar.y + 0.5, bar.x + bar.w, bar.y + 0.5, pal.border_subtle, 1.0);
    push_hit(app, bar, HitAction::ToolbarBackground, CursorKind::Arrow, None);

    let (total, sel_count, sel_bytes, git_opt) = {
        let pane = app.active_pane();
        (pane.visible_entries.len(), pane.selected.len(), pane.selected_bytes, pane.git.clone())
    };

    let left_text = if sel_count > 0 {
        if app.show_file_sizes && sel_bytes > 0 {
            format!("{total} items · {sel_count} selected ({})", format_size(sel_bytes))
        } else {
            format!("{total} items · {sel_count} selected")
        }
    } else {
        format!("{total} items")
    };

    let mut rx = bar.x + bar.w - 10.0;

    let compact_term = bar.w < 460.0;
    let term_w = if compact_term { 26.0 } else { 82.0 };
    let term_r = Rect::new(rx - term_w, bar.y + 3.0, term_w, bar.h - 6.0);
    let term_hov = ui_hovered(app, term_r);
    let term_press = ui_pressed(app, term_r);
    if let Some(bg) = interactive_bg(term_hov, term_press, false, false, pal) {
        gfx.fill_rounded_rect(term_r, 5.0, bg);
    }
    let term_col = if term_hov || term_press { pal.text_primary } else { pal.text_secondary };
    if compact_term {
        gfx.draw_text(theme::icons::TERMINAL, term_r, FontKey::Icon10, term_col, TextAlign::Center);
    } else {
        gfx.draw_text(theme::icons::TERMINAL, Rect::new(term_r.x + 6.0, term_r.y, 13.0, term_r.h), FontKey::Icon10, term_col, TextAlign::Center);
        gfx.draw_text("Terminal", Rect::new(term_r.x + 21.0, term_r.y, term_r.w - 25.0, term_r.h), FontKey::Ui11, term_col, TextAlign::Left);
    }
    push_hit(app, term_r, HitAction::ToolbarTerminal, CursorKind::Pointer, Some("Open Terminal Here (Ctrl+`)"));
    rx -= term_w + 6.0;

    if let Some(ref git) = git_opt {
        gfx.draw_line(rx, bar.y + 6.0, rx, bar.y + bar.h - 6.0, pal.border_subtle, 1.0);
        rx -= 6.0;

        let git_mode_on = app.active_pane().git_mode;
        let menu_open = matches!(app.active_menu, Some(ActiveMenu::GitBranch { .. }));

        let max_bw = if bar.w < 440.0 { 112.0 } else { 190.0 };
        let bw = (gfx.measure_text(&git.branch, FontKey::Ui11) + 32.0).clamp(56.0, max_bw);
        let br = Rect::new(rx - bw, bar.y + 3.0, bw, bar.h - 6.0);
        app.anchor_git_branch = br;
        let hov = ui_hovered(app, br);
        let press = ui_pressed(app, br);
        if press {
            gfx.fill_rounded_rect(br, 5.0, pal.bg_pressed);
        } else if git_mode_on {
            gfx.fill_rounded_rect(br, 5.0, pal.bg_selected);
        } else if menu_open || hov {
            gfx.fill_rounded_rect(br, 5.0, pal.bg_hover);
        }
        let icon_col = if git_mode_on || menu_open || hov || press { pal.text_primary } else { pal.text_secondary };
        let text_col = if git_mode_on || menu_open || hov || press { pal.text_primary } else { pal.text_secondary };
        draw_git_branch_icon(
            gfx,
            Rect::new(br.x + 8.0, br.y + (br.h - 12.0) * 0.5, 12.0, 12.0),
            icon_col,
        );
        gfx.draw_text(
            &git.branch,
            Rect::new(br.x + 24.0, br.y, br.w - 32.0, br.h),
            FontKey::Ui11,
            text_col,
            TextAlign::Left,
        );
        push_hit(
            app,
            br,
            HitAction::StatusGitToggleMode,
            CursorKind::Pointer,
            Some("Left-click: Toggle Git View · Right-click: Branches & Sync"),
        );
        rx -= bw + 4.0;
    }

    let left_max_w = (rx - (bar.x + 20.0)).max(40.0);
    let left_r = Rect::new(bar.x + 16.0, bar.y, left_max_w, bar.h);
    gfx.push_clip(left_r);
    gfx.draw_text(&left_text, left_r, FontKey::Ui115, pal.text_muted, TextAlign::Left);
    gfx.pop_clip();
}

fn compute_context_menu_origin(
    cursor_x: f32,
    cursor_y: f32,
    menu_w: f32,
    menu_h: f32,
    win_w: f32,
    win_h: f32,
    margin: f32,
) -> (f32, f32) {
    let min_x = margin;
    let max_x = (win_w - menu_w - margin).max(margin);
    let min_y = margin;
    let max_y = (win_h - menu_h - margin).max(margin);

    let mx = if cursor_x + menu_w <= win_w - margin {
        cursor_x
    } else if cursor_x - menu_w >= margin {
        cursor_x - menu_w
    } else if win_w - margin - cursor_x >= cursor_x - margin {
        max_x
    } else {
        min_x
    }
    .clamp(min_x, max_x);

    let my = if cursor_y + menu_h <= win_h - margin {
        cursor_y
    } else if cursor_y - menu_h >= margin {
        cursor_y - menu_h
    } else if win_h - margin - cursor_y >= cursor_y - margin {
        max_y
    } else {
        min_y
    }
    .clamp(min_y, max_y);

    (mx, my)
}

fn draw_active_menu(app: &mut VelumApp, gfx: &Renderer, win: Rect, pal: &Palette) {
    let Some(menu) = app.active_menu.clone() else {
        return;
    };

    if let ActiveMenu::GitBranch { anchor } = menu {
        draw_git_branch_flyout(app, gfx, win, anchor, pal);
        return;
    }
    if let ActiveMenu::GitRefsPopup { anchor, refs } = menu {
        draw_git_refs_popup(app, gfx, win, anchor, &refs, pal);
        return;
    }

    struct StripBtn {
        icon: &'static str,
        action: HitAction,
        danger: bool,
        tip: &'static str,
    }
    struct MenuRow {
        dot: Option<bool>,
        icon: Option<&'static str>,
        icon_bmp: Option<String>,
        icon_color: Option<Color>,
        label: String,
        right: &'static str,
        action: HitAction,
        danger: bool,
    }
    impl MenuRow {
        fn simple(
            icon: Option<&'static str>,
            icon_color: Option<Color>,
            label: impl Into<String>,
            right: &'static str,
            action: HitAction,
        ) -> Self {
            Self {
                dot: None,
                icon,
                icon_bmp: None,
                icon_color,
                label: label.into(),
                right,
                action,
                danger: false,
            }
        }
        fn bmp(
            key: impl Into<String>,
            fallback: Option<&'static str>,
            fallback_color: Option<Color>,
            label: impl Into<String>,
            right: &'static str,
            action: HitAction,
        ) -> Self {
            Self {
                dot: None,
                icon: fallback,
                icon_bmp: Some(key.into()),
                icon_color: fallback_color,
                label: label.into(),
                right,
                action,
                danger: false,
            }
        }
        fn verb(id: String, label: String, icon_key: String, target: PathBuf) -> Self {
            Self {
                dot: None,
                icon: Some(theme::icons::OPEN_NEW_WINDOW),
                icon_bmp: Some(icon_key),
                icon_color: None,
                label,
                right: "",
                action: HitAction::CtxShellVerb { verb_id: id, target },
                danger: false,
            }
        }
    }
    enum MenuEntry {
        ActionStrip(Vec<StripBtn>),
        TagStrip(Option<FileTag>),
        Row(MenuRow),
        Sep,
    }

    let push_verbs = |app: &mut VelumApp, items: &mut Vec<MenuEntry>, target: crate::fs::shell_verbs::ShellVerbTarget| -> bool {
        let p = target.path().clone();
        let verbs = app.cached_target_verbs(target);
        if verbs.is_empty() {
            return false;
        }
        items.push(MenuEntry::Sep);
        let mut has_term = false;
        for (id, label, icon_key) in verbs {
            if label.to_ascii_lowercase().contains("terminal") {
                has_term = true;
            }
            items.push(MenuEntry::Row(MenuRow::verb(id, label, icon_key, p.clone())));
        }
        has_term
    };

    let bg_dir = app.active_pane().dir.clone();
    let term_row = |app: &mut VelumApp, label: &'static str, right: &'static str, action: HitAction| -> MenuRow {
        let term_key = app.cached_bg_verbs(&bg_dir).1;
        if let Some(k) = term_key {
            MenuRow::bmp(k, Some(theme::icons::TERMINAL), None, label, right, action)
        } else {
            MenuRow::simple(Some(theme::icons::TERMINAL), None, label, right, action)
        }
    };
    let folder_key: &'static str = if app.icon_cache.contains_key("__folder_jumbo__") {
        "__folder_jumbo__"
    } else {
        "__folder_sm__"
    };

    let build_extract_items = |target: &PathBuf| -> Vec<MenuEntry> {
        let raw_name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Archive");
        let stem = raw_name
            .strip_suffix(".tar.gz")
            .or_else(|| raw_name.strip_suffix(".tar.bz2"))
            .or_else(|| raw_name.strip_suffix(".tar.xz"))
            .or_else(|| raw_name.strip_suffix(".tar.zst"))
            .unwrap_or_else(|| target.file_stem().and_then(|s| s.to_str()).unwrap_or("Archive"));
        let short_stem = if stem.chars().count() > 18 {
            let mut s: String = stem.chars().take(16).collect();
            s.push_str("...");
            s
        } else {
            stem.to_string()
        };
        vec![
            MenuEntry::Row(MenuRow::simple(Some(theme::icons::DOWNLOAD), None, "Extract here", "", HitAction::MenuExtractHere(target.clone()))),
            MenuEntry::Row(MenuRow::bmp(folder_key, Some(theme::icons::FOLDER), Some(theme::ACCENT_AMBER), format!("Extract to \"{short_stem}\\\""), "", HitAction::MenuExtractSubfolder(target.clone()))),
            MenuEntry::Sep,
            MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Extract to...", "", HitAction::MenuExtractChooseFolder(target.clone()))),
        ]
    };

    let mut items: Vec<MenuEntry> = Vec::new();
    let mut flyout: Option<(usize, Vec<MenuEntry>)> = None;
    let (mut mx, mut my, menu_w, is_context_menu) = match &menu {
        ActiveMenu::Extract { anchor, target } => {
            items = build_extract_items(target);
            (anchor.x, anchor.y + anchor.h + 5.0, 238.0, false)
        }
        ActiveMenu::New { anchor } => {
            items.push(MenuEntry::Row(MenuRow::bmp(folder_key, Some(theme::icons::FOLDER), Some(theme::ACCENT_AMBER), "Folder", "Ctrl+Shift+N", HitAction::MenuNewFolder)));
            let mut added_sep = false;
            for (i, sn) in app.shell_new_items.iter().enumerate() {
                if sn.ext != "lnk" && !added_sep {
                    items.push(MenuEntry::Sep);
                    added_sep = true;
                }
                items.push(MenuEntry::Row(MenuRow::bmp(sn.icon_key.clone(), Some(theme::icons::FILE), None, sn.label.clone(), "", HitAction::MenuShellNew(i))));
            }
            if app.shell_new_items.is_empty() {
                items.push(MenuEntry::Sep);
                items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:txt", Some(theme::icons::DOCUMENT), None, "Text Document", ".txt", HitAction::MenuNewText)));
                items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:ps1", Some(theme::icons::CODE), None, "PowerShell Script", ".ps1", HitAction::MenuNewPs1)));
                items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:md", Some(theme::icons::DOCUMENT), None, "Markdown Note", ".md", HitAction::MenuNewMd)));
            }
            (anchor.x, anchor.y + anchor.h + 5.0, 232.0, false)
        }
        ActiveMenu::Sort { anchor } => {
            let p = app.active_pane();
            items = vec![
                MenuEntry::Row(MenuRow { dot: Some(p.sort_by == SortBy::Name), icon: None, icon_bmp: None, icon_color: None, label: "Name".into(), right: "", action: HitAction::MenuSortField(SortBy::Name), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.sort_by == SortBy::Modified), icon: None, icon_bmp: None, icon_color: None, label: "Date modified".into(), right: "", action: HitAction::MenuSortField(SortBy::Modified), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.sort_by == SortBy::Type), icon: None, icon_bmp: None, icon_color: None, label: "Type".into(), right: "", action: HitAction::MenuSortField(SortBy::Type), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.sort_by == SortBy::Size), icon: None, icon_bmp: None, icon_color: None, label: "Size".into(), right: "", action: HitAction::MenuSortField(SortBy::Size), danger: false }),
                MenuEntry::Sep,
                MenuEntry::Row(MenuRow { dot: Some(p.sort_asc), icon: None, icon_bmp: None, icon_color: None, label: "Ascending".into(), right: "", action: HitAction::MenuSortOrder(true), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(!p.sort_asc), icon: None, icon_bmp: None, icon_color: None, label: "Descending".into(), right: "", action: HitAction::MenuSortOrder(false), danger: false }),
                MenuEntry::Sep,
                MenuEntry::Row(MenuRow { dot: Some(p.group_by == GroupBy::Date), icon: None, icon_bmp: None, icon_color: None, label: "Group by date".into(), right: "", action: HitAction::MenuGroupByDate, danger: false }),
            ];
            (anchor.x + anchor.w - 180.0, anchor.y + anchor.h + 5.0, 180.0, false)
        }
        ActiveMenu::View { anchor } => {
            let p = app.active_pane();
            items = vec![
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::ExtraLargeIcons), icon: Some(theme::icons::GRID), icon_bmp: None, icon_color: None, label: "Extra large icons".into(), right: "", action: HitAction::MenuViewMode(ViewMode::ExtraLargeIcons), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::LargeIcons), icon: Some(theme::icons::GRID), icon_bmp: None, icon_color: None, label: "Large icons".into(), right: "", action: HitAction::MenuViewMode(ViewMode::LargeIcons), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::MediumIcons), icon: Some(theme::icons::GRID), icon_bmp: None, icon_color: None, label: "Medium icons".into(), right: "Ctrl+3", action: HitAction::MenuViewMode(ViewMode::MediumIcons), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::SmallIcons), icon: Some(theme::icons::GRID), icon_bmp: None, icon_color: None, label: "Small icons".into(), right: "", action: HitAction::MenuViewMode(ViewMode::SmallIcons), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::List), icon: Some(theme::icons::LIST), icon_bmp: None, icon_color: None, label: "List".into(), right: "Ctrl+1", action: HitAction::MenuViewMode(ViewMode::List), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::Details), icon: Some(theme::icons::LIST), icon_bmp: None, icon_color: None, label: "Details".into(), right: "Ctrl+2", action: HitAction::MenuViewMode(ViewMode::Details), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::Tiles), icon: Some(theme::icons::GRID), icon_bmp: None, icon_color: None, label: "Tiles".into(), right: "", action: HitAction::MenuViewMode(ViewMode::Tiles), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::Content), icon: Some(theme::icons::LIST), icon_bmp: None, icon_color: None, label: "Content".into(), right: "", action: HitAction::MenuViewMode(ViewMode::Content), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.view_mode == ViewMode::Columns), icon: Some(theme::icons::COLUMNS), icon_bmp: None, icon_color: None, label: "Miller Columns".into(), right: "Ctrl+4", action: HitAction::MenuViewMode(ViewMode::Columns), danger: false }),
                MenuEntry::Sep,
                MenuEntry::Row(MenuRow { dot: Some(app.show_extensions), icon: Some(theme::icons::RENAME), icon_bmp: None, icon_color: None, label: "File name extensions".into(), right: "", action: HitAction::MenuToggleExtensions, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.show_hidden), icon: Some(theme::icons::MORE), icon_bmp: None, icon_color: None, label: "Hidden items".into(), right: "Ctrl+H", action: HitAction::MenuToggleHidden, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.show_file_sizes), icon: Some(theme::icons::DOCUMENT), icon_bmp: None, icon_color: None, label: "File sizes".into(), right: "", action: HitAction::MenuToggleFileSizes, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.show_folder_sizes), icon: Some(theme::icons::FOLDER), icon_bmp: None, icon_color: None, label: "Folder sizes".into(), right: "", action: HitAction::MenuToggleFolderSizes, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.show_tags), icon: Some(theme::icons::TAG), icon_bmp: None, icon_color: None, label: "Color tags".into(), right: "", action: HitAction::MenuToggleTags, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(p.group_by == GroupBy::Date), icon: Some(theme::icons::SORT), icon_bmp: None, icon_color: None, label: "Group by date".into(), right: "", action: HitAction::MenuGroupByDate, danger: false }),
                MenuEntry::Sep,
                MenuEntry::Row(MenuRow { dot: Some(app.dual_pane), icon: Some(theme::icons::SPLIT), icon_bmp: None, icon_color: None, label: "Dual pane".into(), right: "Ctrl+\\", action: HitAction::MenuToggleDualPane, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.preview_open), icon: Some(theme::icons::PREVIEW), icon_bmp: None, icon_color: None, label: "Preview pane".into(), right: "Space", action: HitAction::MenuTogglePreview, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(pal.is_dark), icon: Some(if pal.is_dark { theme::icons::MOON } else { theme::icons::SUN }), icon_bmp: None, icon_color: None, label: "Dark Mica".into(), right: "Ctrl+Shift+M", action: HitAction::MenuToggleTheme, danger: false }),
            ];
            (anchor.x + anchor.w - 236.0, anchor.y + anchor.h + 5.0, 236.0, false)
        }
        ActiveMenu::SplitPane { anchor } => {
            if !app.dual_pane {
                items = vec![
                    MenuEntry::Row(MenuRow::simple(Some(theme::icons::SPLIT), None, "Split vertically", "Alt+Shift+V", HitAction::MenuSplitVertical)),
                    MenuEntry::Row(MenuRow::simple(Some(theme::icons::COLUMNS), None, "Split horizontally", "Alt+Shift+H", HitAction::MenuSplitHorizontal)),
                ];
            } else {
                items = vec![
                    MenuEntry::Row(MenuRow { dot: Some(app.split_vertical), icon: Some(theme::icons::SPLIT), icon_bmp: None, icon_color: None, label: "Arrange vertically".into(), right: "Alt+Shift+V", action: HitAction::MenuSplitVertical, danger: false }),
                    MenuEntry::Row(MenuRow { dot: Some(!app.split_vertical), icon: Some(theme::icons::COLUMNS), icon_bmp: None, icon_color: None, label: "Arrange horizontally".into(), right: "Alt+Shift+H", action: HitAction::MenuSplitHorizontal, danger: false }),
                    MenuEntry::Sep,
                    MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Swap panes", "", HitAction::MenuSwapPanes)),
                    MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Close active pane", "Ctrl+Shift+W", HitAction::MenuClosePane(app.active_pane_idx))),
                ];
            }
            (anchor.x + anchor.w - 236.0, anchor.y + anchor.h + 5.0, 236.0, false)
        }
        ActiveMenu::More { anchor } => {
            let (has_sel, has_zip, is_recycle, is_net, sel_paths) = {
                let pane = app.active_pane();
                let has_zip = pane.archive.is_some()
                    || pane
                        .primary_selected
                        .as_ref()
                        .is_some_and(|p| crate::fs::archive::is_extractable_archive(p));
                (!pane.selected.is_empty(), has_zip, pane.is_recycle_view, pane.is_network_view, pane.selected.iter().cloned().collect::<Vec<_>>())
            };
            let fit = SubToolbarFit::compute(app.layout.subtoolbar.w, is_recycle, is_net, app.dual_pane);

            let mut pushed_top = false;
            if !fit.show_view {
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GRID), None, "View", "›", HitAction::ToolbarViewMenu)));
                pushed_top = true;
            }
            if !fit.show_sort {
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SORT), None, "Sort", "›", HitAction::ToolbarSortMenu)));
                pushed_top = true;
            }
            if !is_recycle && !is_net && !fit.show_new {
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PLUS), None, "New", "›", HitAction::ToolbarNewMenu)));
                pushed_top = true;
            }
            if !fit.show_split {
                let split_lbl = if app.dual_pane { "Split pane options" } else { "Split pane" };
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COLUMNS), None, split_lbl, "›", HitAction::ToolbarSplitMenu)));
                pushed_top = true;
            }
            if !fit.show_preview {
                let prev_lbl = if app.preview_open { "Hide preview" } else { "Preview pane" };
                let prev_col = if app.preview_open { Some(theme::ACCENT_CYAN) } else { None };
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PREVIEW), prev_col, prev_lbl, "Space", HitAction::ToolbarPreviewToggle)));
                pushed_top = true;
            }
            if pushed_top {
                items.push(MenuEntry::Sep);
            }

            let mut pushed_actions = false;
            if is_recycle {
                if !fit.show_restore {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Restore selected", "", HitAction::ToolbarRestoreRecycle)));
                    pushed_actions = true;
                }
                if !fit.show_empty_bin {
                    items.push(MenuEntry::Row(MenuRow { dot: None, icon: Some(theme::icons::TRASH), icon_bmp: None, icon_color: Some(theme::ACCENT_RED), label: "Empty Recycle Bin".into(), right: "", action: HitAction::ToolbarEmptyRecycle, danger: true }));
                    pushed_actions = true;
                }
            } else if is_net {
                if !fit.show_connect_share {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::MAP_DRIVE), None, "Connect Share...", "", HitAction::OpenNetworkConnectModal)));
                    pushed_actions = true;
                }
                if !fit.show_connect_ftp {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GLOBE), Some(theme::ACCENT_CYAN), "Connect FTP / FTPS...", "", HitAction::OpenFtpConnectModal)));
                    pushed_actions = true;
                }
            } else {
                if !fit.show_cut && has_sel {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CUT), None, "Cut", "Ctrl+X", HitAction::ToolbarCut)));
                    pushed_actions = true;
                }
                if !fit.show_copy && has_sel {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COPY), None, "Copy", "Ctrl+C", HitAction::ToolbarCopy)));
                    pushed_actions = true;
                }
                if !fit.show_paste && app.cached_has_clipboard_files() {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PASTE), None, "Paste", "Ctrl+V", HitAction::ToolbarPaste)));
                    pushed_actions = true;
                }
                if !fit.show_rename && has_sel {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::RENAME), None, "Rename", "F2", HitAction::ToolbarRename)));
                    pushed_actions = true;
                }
                if !fit.show_share && has_sel {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SHARE), None, "Copy path", "", HitAction::ToolbarShare)));
                    pushed_actions = true;
                }
                if !fit.show_extract && has_zip {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::ARCHIVE), None, "Extract", "›", HitAction::ToolbarExtract)));
                    pushed_actions = true;
                }
                if !fit.show_delete && has_sel {
                    items.push(MenuEntry::Row(MenuRow { dot: None, icon: Some(theme::icons::TRASH), icon_bmp: None, icon_color: Some(theme::ACCENT_RED), label: "Delete".into(), right: "Del", action: HitAction::ToolbarDelete, danger: true }));
                    pushed_actions = true;
                }
            }
            if pushed_actions {
                items.push(MenuEntry::Sep);
            }

            let pin_target: Option<PathBuf> = {
                let pane = app.active_pane();
                if pane.is_home_view || pane.is_recycle_view || pane.is_network_view || pane.is_cloud_view || pane.ftp.is_some() {
                    None
                } else if let Some(ref sel) = pane.primary_selected {
                    app.cached_is_dir(sel).then(|| sel.clone())
                } else {
                    app.cached_is_dir(&pane.dir).then(|| pane.dir.clone())
                }
            };
            if let Some(target) = pin_target {
                let qa_pinned = is_pinned_in_quick_access(&app.places, &app.settings, &target);
                let sb_pinned = is_pinned_in_sidebar(&app.places, &app.settings, &target);
                let sb_id = default_sidebar_id_for_path(&app.places, &target).unwrap_or("pin-sb-").to_string();
                if qa_pinned {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from Quick access", "", HitAction::CtxUnpinQuickAccess(target.clone()))));
                } else {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to Quick access", "", HitAction::CtxPinQuickAccess(target.clone()))));
                }
                if sb_pinned {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from sidebar", "", HitAction::CtxRemoveSidebar { id: sb_id, path: Some(target) })));
                } else {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to sidebar", "", HitAction::CtxPinSidebar(target))));
                }
                items.push(MenuEntry::Sep);
            }

            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SELECT_ALL), None, "Select all", "Ctrl+A", HitAction::MenuSelectAll)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FILTER), None, "Select by pattern...", "Ctrl+Shift+S", HitAction::SelectPatternOpen)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLEAR_SELECTION), None, "Select none", "Esc", HitAction::MenuClearSelection)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Invert selection", "", HitAction::MenuInvertSelection)));
            if !app.undo_stack.is_empty() || !app.redo_stack.is_empty() {
                items.push(MenuEntry::Sep);
                if !app.undo_stack.is_empty() {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Undo", "Ctrl+Z", HitAction::UndoAction)));
                }
                if !app.redo_stack.is_empty() {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Redo", "Ctrl+Y", HitAction::RedoAction)));
                }
            }
            if has_sel && !sel_paths.is_empty() {
                items.push(MenuEntry::Sep);
                items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Compress to archive...", "", HitAction::CompressOpenModal(sel_paths))));
            }
            if app.dual_pane {
                let cmp_on = app.panes.iter().any(|p| p.compare_active);
                items.push(MenuEntry::Row(MenuRow { dot: Some(cmp_on), icon: Some(theme::icons::SWITCH), icon_bmp: None, icon_color: None, label: "Compare panes".into(), right: "", action: HitAction::ComparePanesToggle, danger: false }));
            }
            items.push(MenuEntry::Sep);
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::RENAME), None, "Batch Rename...", "", HitAction::MenuBatchRename)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_NEW_WINDOW), None, "New Window", "Ctrl+N", HitAction::NewWindow)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GIT_BRANCH), None, "Clone Git Repo...", "", HitAction::MenuGitCloneModal)));
            items.push(MenuEntry::Row(term_row(app, "Open Terminal Here", "Ctrl+`", HitAction::MenuOpenTerminal)));
            items.push(MenuEntry::Sep);
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
            (anchor.x + anchor.w - 236.0, anchor.y + anchor.h + 5.0, 236.0, false)
        }
        ActiveMenu::BreadcrumbSiblings { x, y, siblings, .. } => {
            for (name, path) in siblings.iter().take(16) {
                items.push(MenuEntry::Row(MenuRow::bmp(folder_key, Some(theme::icons::FOLDER), Some(theme::ACCENT_AMBER), name.clone(), "", HitAction::CtxOpenInNewPane(path.clone()))));
            }
            if items.is_empty() {
                items.push(MenuEntry::Row(MenuRow::simple(None, None, "No subfolders", "", HitAction::MenuDismiss)));
            }
            (*x, *y, 224.0, false)
        }
        ActiveMenu::HistoryDropdown { x, y, pane_id, forward, entries } => {
            for (label, steps) in entries.iter().take(16) {
                items.push(MenuEntry::Row(MenuRow::simple(
                    Some(theme::icons::FOLDER),
                    Some(theme::ACCENT_AMBER),
                    label.clone(),
                    "",
                    HitAction::HistoryJump { pane_id: *pane_id, forward: *forward, steps: *steps },
                )));
            }
            if items.is_empty() {
                items.push(MenuEntry::Row(MenuRow::simple(None, None, "Empty history", "", HitAction::MenuDismiss)));
            }
            (*x, *y, 246.0, false)
        }
        ActiveMenu::AddressAutocomplete { x, y, w, suggestions, selected } => {
            for (i, (label, _)) in suggestions.iter().take(10).enumerate() {
                items.push(MenuEntry::Row(MenuRow {
                    dot: Some(i == *selected),
                    icon: Some(theme::icons::FOLDER),
                    icon_bmp: None,
                    icon_color: Some(theme::ACCENT_AMBER),
                    label: label.clone(),
                    right: if i == *selected { "Tab" } else { "" },
                    action: HitAction::AddressSuggestionClick(i),
                    danger: false,
                }));
            }
            (*x, *y, w.clamp(220.0, 480.0), false)
        }
        ActiveMenu::ListColumnMenu { x, y } => {
            items = vec![
                MenuEntry::Row(MenuRow { dot: Some(true), icon: None, icon_bmp: None, icon_color: None, label: "Name".into(), right: "", action: HitAction::Noop, danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.settings.list_show_modified), icon: None, icon_bmp: None, icon_color: None, label: "Date modified".into(), right: "", action: HitAction::ToggleListCol(ListColResizeKind::Modified), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.settings.list_show_type), icon: None, icon_bmp: None, icon_color: None, label: "Type".into(), right: "", action: HitAction::ToggleListCol(ListColResizeKind::Type), danger: false }),
                MenuEntry::Row(MenuRow { dot: Some(app.settings.list_show_size), icon: None, icon_bmp: None, icon_color: None, label: "Size".into(), right: "", action: HitAction::ToggleListCol(ListColResizeKind::Size), danger: false }),
                MenuEntry::Sep,
                MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Reset column widths", "", HitAction::ColHeaderResetWidths)),
            ];
            (*x, *y, 204.0, true)
        }
        ActiveMenu::GitBranch { .. } | ActiveMenu::GitRefsPopup { .. } => unreachable!(),
        ActiveMenu::Context { x, y, pane_id, show_more, show_new_sub, show_extract_sub } => {
            let (has_sel, is_recycle, primary_sel, sel_paths, pane_dir, is_ftp, archive_loc, is_search) = {
                let pane = &app.panes[*pane_id];
                let sel_paths: Vec<PathBuf> = pane.selected.iter().cloned().collect();
                (
                    !pane.selected.is_empty(),
                    pane.is_recycle_view,
                    pane.primary_selected.clone(),
                    sel_paths,
                    pane.dir.clone(),
                    pane.ftp.is_some(),
                    pane.archive.clone(),
                    pane.is_search_mode,
                )
            };
            let has_zip = primary_sel
                .as_ref()
                .is_some_and(|p| crate::fs::archive::is_extractable_archive(p));
            if let Some(arc) = archive_loc {
                if has_sel {
                    items.push(MenuEntry::ActionStrip(vec![
                        StripBtn { icon: theme::icons::COPY, action: HitAction::CtxCopy, danger: false, tip: "Copy to Clipboard (Ctrl+C)" },
                    ]));
                    items.push(MenuEntry::Sep);
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open", "Enter", HitAction::CtxOpen)));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COPY), None, "Copy", "Ctrl+C", HitAction::CtxCopy)));
                    items.push(MenuEntry::Sep);
                }
                if *show_extract_sub {
                    flyout = Some((items.len(), build_extract_items(&arc.archive_path)));
                }
                items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Extract All", "›", HitAction::CtxToggleExtractSubmenu)));
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Refresh", "F5", HitAction::NavRefresh)));
            } else if is_recycle {
                if has_sel {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), Some(theme::ACCENT_CYAN), "Restore", "", HitAction::CtxRestoreRecycle)));
                    items.push(MenuEntry::Row(MenuRow { dot: None, icon: Some(theme::icons::TRASH), icon_bmp: None, icon_color: Some(theme::ACCENT_RED), label: "Delete Permanently".into(), right: "Del", action: HitAction::CtxDelete(true), danger: true }));
                    items.push(MenuEntry::Sep);
                }
                items.push(MenuEntry::Row(MenuRow { dot: None, icon: Some(theme::icons::TRASH), icon_bmp: None, icon_color: Some(theme::ACCENT_RED), label: "Empty Recycle Bin".into(), right: "", action: HitAction::ToolbarEmptyRecycle, danger: true }));
            } else if has_sel {
                items.push(MenuEntry::ActionStrip(vec![
                    StripBtn { icon: theme::icons::CUT, action: HitAction::CtxCut, danger: false, tip: "Cut (Ctrl+X)" },
                    StripBtn { icon: theme::icons::COPY, action: HitAction::CtxCopy, danger: false, tip: "Copy (Ctrl+C)" },
                    StripBtn { icon: theme::icons::RENAME, action: HitAction::CtxRename, danger: false, tip: "Rename (F2)" },
                    StripBtn { icon: theme::icons::LINK, action: HitAction::CtxCopyPath, danger: false, tip: "Copy Path (Ctrl+Shift+C)" },
                    StripBtn { icon: theme::icons::TRASH, action: HitAction::CtxDelete(false), danger: true, tip: "Delete (Del) · Shift+Click permanent" },
                ]));
                items.push(MenuEntry::Sep);
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open", "Enter", HitAction::CtxOpen)));
                if let Some(ref p) = primary_sel {
                    let ext = p
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if app.cached_is_dir(p) && !is_ftp {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_NEW_WINDOW), None, "Open in new tab", "", HitAction::CtxOpenInNewTab(p.clone()))));
                        if app.settings.ctx_open_in_new_pane {
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SPLIT), None, "Open in new pane", "", HitAction::CtxOpenInNewPane(p.clone()))));
                        }
                    } else if !is_ftp {
                        if matches!(ext.as_str(), "exe" | "msi" | "bat" | "cmd" | "ps1" | "msc") {
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SHIELD), None, "Run as administrator", "", HitAction::CtxRunAsAdmin(p.clone()))));
                        }
                        if matches!(ext.as_str(), "iso" | "img" | "vhd" | "vhdx") {
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::DRIVE), None, "Mount", "", HitAction::CtxMountImage(p.clone()))));
                        }
                        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp") {
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::IMAGE), None, "Set as desktop background", "", HitAction::CtxSetWallpaper(p.clone()))));
                        }
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_WITH), None, "Open with...", "", HitAction::CtxOpenWith)));
                        if app.settings.text_editor != theme::TextEditorApp::SystemDefault {
                            let ed_lbl = format!("Edit with {}", app.settings.text_editor.label());
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CODE), None, ed_lbl, "", HitAction::CtxOpenInEditor)));
                        }
                    }
                    if !is_ftp && (is_search || ext == "lnk") {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open file location", "", HitAction::CtxOpenFileLocation(p.clone()))));
                    }
                    if !is_ftp {
                        if !sel_paths.is_empty() {
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COPY), None, "Duplicate", "Ctrl+D", HitAction::CtxDuplicate)));
                            if app.dual_pane {
                                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COPY), None, "Copy to other pane", "", HitAction::CtxTransferOtherPane(false))));
                                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SPLIT), None, "Move to other pane", "", HitAction::CtxTransferOtherPane(true))));
                            }
                        }
                        if has_zip {
                            if *show_extract_sub {
                                flyout = Some((items.len(), build_extract_items(p)));
                            }
                            items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Extract", "›", HitAction::CtxToggleExtractSubmenu)));
                        } else if !sel_paths.is_empty() {
                            items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Compress to ZIP", "", HitAction::CtxCompressZip(sel_paths.clone()))));
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::ARCHIVE), None, "Compress to archive...", "", HitAction::CompressOpenModal(sel_paths.clone()))));
                        }
                    }
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy as path", "Ctrl+Shift+C", HitAction::CtxCopyPath)));
                if !is_ftp {
                    if let Some(ref p) = primary_sel {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LOCK), None, "Permissions...", "", HitAction::CtxPermissions(p.clone()))));
                    }
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "Alt+Enter", HitAction::CtxProperties)));
                }
                let in_cloud = !is_ftp
                    && (app.cloud_drive_for_path(&pane_dir).is_some()
                        || app.panes[*pane_id]
                            .visible_entries
                            .iter()
                            .any(|e| sel_paths.contains(&e.path) && e.cloud_state != crate::fs::CloudSyncState::None));
                if in_cloud && !sel_paths.is_empty() {
                    let sel_state = app.panes[*pane_id]
                        .visible_entries
                        .iter()
                        .find(|e| Some(&e.path) == primary_sel.as_ref())
                        .map(|e| e.cloud_state)
                        .unwrap_or(crate::fs::CloudSyncState::None);
                    items.push(MenuEntry::Sep);
                    items.push(MenuEntry::Row(MenuRow {
                        dot: Some(sel_state == crate::fs::CloudSyncState::AlwaysLocal),
                        icon: Some(theme::icons::CHECK),
                        icon_bmp: None,
                        icon_color: Some(theme::ACCENT_GREEN),
                        label: "Always keep on this device".into(),
                        right: "",
                        action: HitAction::CtxCloudPin { paths: sel_paths.clone(), pin: true },
                        danger: false,
                    }));
                    items.push(MenuEntry::Row(MenuRow {
                        dot: Some(sel_state == crate::fs::CloudSyncState::OnlineOnly),
                        icon: Some(theme::icons::CLOUD),
                        icon_bmp: None,
                        icon_color: None,
                        label: "Free up space".into(),
                        right: "",
                        action: HitAction::CtxCloudPin { paths: sel_paths.clone(), pin: false },
                        danger: false,
                    }));
                }
                if !is_ftp && app.panes[*pane_id].git_mode {
                    if let Some(ref git) = app.panes[*pane_id].git {
                        let any_unstaged = sel_paths.iter().any(|p| {
                            git.unstaged_paths.contains(p) || (git.folder_dirty.contains_key(p) && app.cached_is_dir(p))
                        });
                        let any_staged = sel_paths.iter().any(|p| git.staged_paths.contains(p));
                        let discard_paths: Vec<PathBuf> = sel_paths
                            .iter()
                            .filter(|p| {
                                git.unstaged_paths.contains(*p)
                                    && git.statuses.get(*p) != Some(&GitFileState::Untracked)
                            })
                            .cloned()
                            .collect();
                        let primary_sha = primary_sel
                            .as_ref()
                            .and_then(|p| git.commits.get(p))
                            .map(|m| m.sha.clone());
                        if any_unstaged || any_staged || !discard_paths.is_empty() || primary_sha.is_some() {
                            items.push(MenuEntry::Sep);
                            if any_unstaged {
                                items.push(MenuEntry::Row(MenuRow::simple(
                                    Some(theme::icons::PLUS),
                                    Some(theme::ACCENT_GREEN),
                                    "Stage changes",
                                    "",
                                    HitAction::GitStagePaths(sel_paths.clone()),
                                )));
                            }
                            if any_staged {
                                items.push(MenuEntry::Row(MenuRow::simple(
                                    Some(theme::icons::MINUS),
                                    Some(theme::ACCENT_AMBER),
                                    "Unstage changes",
                                    "",
                                    HitAction::GitUnstagePaths(sel_paths.clone()),
                                )));
                            }
                            if !discard_paths.is_empty() {
                                items.push(MenuEntry::Row(MenuRow {
                                    dot: None,
                                    icon: Some(theme::icons::TRASH),
                                    icon_bmp: None,
                                    icon_color: Some(theme::ACCENT_RED),
                                    label: "Discard changes".into(),
                                    right: "",
                                    action: HitAction::GitDiscardPaths(discard_paths),
                                    danger: true,
                                }));
                            }
                            if let Some(sha) = primary_sha {
                                items.push(MenuEntry::Row(MenuRow::simple(
                                    Some(theme::icons::CODE),
                                    None,
                                    format!("Copy commit SHA ({sha})"),
                                    "",
                                    HitAction::GitCopySha(sha),
                                )));
                            }
                        }
                    }
                }
                if app.show_tags && !is_ftp {
                    items.push(MenuEntry::Sep);
                    let active_tag = primary_sel.as_ref().and_then(|p| app.fs.tags.get(p));
                    items.push(MenuEntry::TagStrip(active_tag));
                }
                if !is_ftp {
                    if let Some(ref p) = primary_sel {
                        let target = if app.cached_is_dir(p) {
                            crate::fs::shell_verbs::ShellVerbTarget::Directory(p.clone())
                        } else {
                            crate::fs::shell_verbs::ShellVerbTarget::File(p.clone())
                        };
                        let has_term = push_verbs(app, &mut items, target);
                        if !has_term {
                            if !app.show_tags {
                                items.push(MenuEntry::Sep);
                            }
                            items.push(MenuEntry::Row(term_row(app, "Open in Terminal", "", HitAction::CtxOpenTerminal)));
                        }
                    }
                    items.push(MenuEntry::Sep);
                    if *show_more {
                        let target = primary_sel.clone().unwrap_or_else(|| pane_dir.clone());
                        let mut more_items = Vec::new();
                        if app.cached_is_dir(&target) {
                            if is_pinned_in_quick_access(&app.places, &app.settings, &target) {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from Quick access", "", HitAction::CtxUnpinQuickAccess(target.clone()))));
                            } else {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to Quick access", "", HitAction::CtxPinQuickAccess(target.clone()))));
                            }
                            if is_pinned_in_sidebar(&app.places, &app.settings, &target) {
                                let sb_id = default_sidebar_id_for_path(&app.places, &target).unwrap_or("pin-sb-").to_string();
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from sidebar", "", HitAction::CtxRemoveSidebar { id: sb_id, path: Some(target.clone()) })));
                            } else {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to sidebar", "", HitAction::CtxPinSidebar(target.clone()))));
                            }
                        }
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_WITH), None, "Open with...", "", HitAction::CtxOpenWith)));
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Create shortcut", "", HitAction::CtxCreateShortcut(target.clone()))));
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy quoted path", "Ctrl+Alt+C", HitAction::CtxCopyQuotedPath(target.clone()))));
                        more_items.push(MenuEntry::Row(MenuRow::bmp("app:powershell", Some(theme::icons::CODE), None, "Open PowerShell here", "", HitAction::CtxOpenPowerShell(target.clone()))));
                        more_items.push(MenuEntry::Row(MenuRow::bmp("app:explorer", Some(theme::icons::FOLDER), None, "Reveal in Explorer", "", HitAction::CtxRevealExplorer)));
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "Alt+Enter", HitAction::CtxHomeProperties(target))));
                        more_items.push(MenuEntry::Sep);
                        more_items.push(MenuEntry::Row(MenuRow { dot: None, icon: Some(theme::icons::TRASH), icon_bmp: None, icon_color: Some(theme::ACCENT_RED), label: "Delete permanently".into(), right: "Shift+Del", action: HitAction::CtxDelete(true), danger: true }));
                        flyout = Some((items.len(), more_items));
                    }
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::MORE), None, "More options", "›", HitAction::CtxToggleMoreMenu)));
                }
            } else {
                if app.cached_has_clipboard_files() {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PASTE), None, "Paste", "Ctrl+V", HitAction::CtxPaste)));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Paste shortcut", "", HitAction::CtxPasteShortcut)));
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Refresh", "F5", HitAction::NavRefresh)));
                if !is_ftp {
                    let has_term = push_verbs(app, &mut items, crate::fs::shell_verbs::ShellVerbTarget::Background(pane_dir.clone()));
                    if !has_term {
                        items.push(MenuEntry::Sep);
                        items.push(MenuEntry::Row(term_row(app, "Open Terminal Here", "Ctrl+`", HitAction::CtxOpenTerminal)));
                    }
                    items.push(MenuEntry::Sep);
                }
                if *show_new_sub {
                    let mut sub_items: Vec<MenuEntry> = Vec::new();
                    sub_items.push(MenuEntry::Row(MenuRow::bmp(folder_key, Some(theme::icons::FOLDER), Some(theme::ACCENT_AMBER), "Folder", "", HitAction::MenuNewFolder)));
                    let mut added_sep = false;
                    for (i, sn) in app.shell_new_items.iter().enumerate() {
                        if sn.ext != "lnk" && !added_sep {
                            sub_items.push(MenuEntry::Sep);
                            added_sep = true;
                        }
                        sub_items.push(MenuEntry::Row(MenuRow::bmp(sn.icon_key.clone(), Some(theme::icons::FILE), None, sn.label.clone(), "", HitAction::MenuShellNew(i))));
                    }
                    if app.shell_new_items.is_empty() {
                        sub_items.push(MenuEntry::Sep);
                        sub_items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:txt", Some(theme::icons::DOCUMENT), None, "Text Document", "", HitAction::MenuNewText)));
                    }
                    flyout = Some((items.len(), sub_items));
                }
                items.push(MenuEntry::Row(MenuRow::bmp(folder_key, Some(theme::icons::FOLDER), Some(theme::ACCENT_AMBER), "New", "›", HitAction::CtxToggleNewSubmenu)));
                if !is_ftp {
                    if *show_more {
                        let target = pane_dir.clone();
                        let mut more_items = Vec::new();
                        if app.cached_is_dir(&target) {
                            if is_pinned_in_quick_access(&app.places, &app.settings, &target) {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from Quick access", "", HitAction::CtxUnpinQuickAccess(target.clone()))));
                            } else {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to Quick access", "", HitAction::CtxPinQuickAccess(target.clone()))));
                            }
                            if is_pinned_in_sidebar(&app.places, &app.settings, &target) {
                                let sb_id = default_sidebar_id_for_path(&app.places, &target).unwrap_or("pin-sb-").to_string();
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from sidebar", "", HitAction::CtxRemoveSidebar { id: sb_id, path: Some(target.clone()) })));
                            } else {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to sidebar", "", HitAction::CtxPinSidebar(target.clone()))));
                            }
                            more_items.push(MenuEntry::Sep);
                        }
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy quoted path", "Ctrl+Alt+C", HitAction::CtxCopyQuotedPath(target.clone()))));
                        more_items.push(MenuEntry::Row(MenuRow::bmp("app:powershell", Some(theme::icons::CODE), None, "Open PowerShell here", "", HitAction::CtxOpenPowerShell(target.clone()))));
                        more_items.push(MenuEntry::Row(MenuRow::bmp("app:explorer", Some(theme::icons::FOLDER), None, "Reveal in Explorer", "", HitAction::CtxRevealExplorer)));
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "Alt+Enter", HitAction::CtxHomeProperties(target))));
                        flyout = Some((items.len(), more_items));
                    }
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::MORE), None, "More options", "›", HitAction::CtxToggleMoreMenu)));
                }
            }
            (*x, *y, 260.0, true)
        }
        ActiveMenu::HomeContext { x, y, pane_id: _, path, is_drive, is_recent, show_more } => {
            if let Some(p) = path.clone() {
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open", "Enter", HitAction::CtxHomeOpen(p.clone()))));
                if app.cached_is_dir(&p) {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_NEW_WINDOW), None, "Open in new tab", "", HitAction::CtxOpenInNewTab(p.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SPLIT), None, "Open in new pane", "", HitAction::CtxOpenInNewPane(p.clone()))));
                }
                if *is_recent {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open file location", "", HitAction::CtxOpenFileLocation(p.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Remove from Recent", "", HitAction::CtxRemoveRecent(p.clone()))));
                } else if !*is_drive {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from Quick access", "", HitAction::CtxUnpinQuickAccess(p.clone()))));
                }
                let drive_info = if *is_drive {
                    let p_trim = p.to_string_lossy();
                    let p_clean = p_trim.trim_end_matches(['\\', '/']);
                    app.places
                        .drives
                        .iter()
                        .find(|d| {
                            d.path.to_string_lossy().trim_end_matches(['\\', '/']).eq_ignore_ascii_case(p_clean)
                        })
                        .map(|d| (d.is_ejectable, d.kind))
                } else {
                    None
                };
                if let Some((is_ejectable, kind)) = drive_info {
                    if is_ejectable {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::DRIVE), None, "Eject", "", HitAction::CtxEjectDrive(p.clone()))));
                    }
                    if kind == crate::fs::DriveKind::Network {
                        let letter = p.to_string_lossy().trim_end_matches('\\').to_string();
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Disconnect", "", HitAction::NetworkDisconnect(letter))));
                    }
                }
                if !*is_drive {
                    items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Compress to ZIP", "", HitAction::CtxCompressZip(vec![p.clone()]))));
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy as path", "Ctrl+Shift+C", HitAction::CtxHomeCopyPath(p.clone()))));
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "Alt+Enter", HitAction::CtxHomeProperties(p.clone()))));
                let target = if *is_drive {
                    crate::fs::shell_verbs::ShellVerbTarget::Drive(p.clone())
                } else if app.cached_is_dir(&p) {
                    crate::fs::shell_verbs::ShellVerbTarget::Directory(p.clone())
                } else {
                    crate::fs::shell_verbs::ShellVerbTarget::File(p.clone())
                };
                let _ = push_verbs(app, &mut items, target);
                items.push(MenuEntry::Sep);
                if *show_more {
                    let mut more_items = Vec::new();
                    if let Some((_is_ejectable, kind)) = drive_info {
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Disk Cleanup...", "", HitAction::CtxDiskCleanup(p.clone()))));
                        if !crate::fs::ops::is_system_drive(&p)
                            && kind != crate::fs::DriveKind::Optical
                            && kind != crate::fs::DriveKind::Network
                        {
                            more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::DRIVE), None, "Format...", "", HitAction::CtxFormatDrive(p.clone()))));
                        }
                        more_items.push(MenuEntry::Sep);
                    }
                    if !*is_drive && app.cached_is_dir(&p) {
                        if is_pinned_in_sidebar(&app.places, &app.settings, &p) {
                            let sb_id = default_sidebar_id_for_path(&app.places, &p).unwrap_or("pin-sb-").to_string();
                            more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from sidebar", "", HitAction::CtxRemoveSidebar { id: sb_id, path: Some(p.clone()) })));
                        } else {
                            more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to sidebar", "", HitAction::CtxPinSidebar(p.clone()))));
                        }
                    }
                    more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy quoted path", "", HitAction::CtxCopyQuotedPath(p.clone()))));
                    more_items.push(MenuEntry::Row(MenuRow::bmp("app:powershell", Some(theme::icons::CODE), None, "Open PowerShell here", "", HitAction::CtxOpenPowerShell(p.clone()))));
                    more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "Alt+Enter", HitAction::CtxHomeProperties(p))));
                    flyout = Some((items.len(), more_items));
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::MORE), None, "More options", "›", HitAction::CtxToggleMoreMenu)));
            } else {
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Refresh", "F5", HitAction::NavRefresh)));
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PLUS), None, "New Tab", "Ctrl+T", HitAction::TabNew)));
                if !app.settings.hidden_qa_paths.is_empty() || !app.settings.hidden_recent_paths.is_empty() {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Restore Quick access items", "", HitAction::CtxRestoreDefaultSidebar)));
                }
                items.push(MenuEntry::Row(term_row(app, "Open Terminal Here", "Ctrl+`", HitAction::CtxOpenTerminal)));
                items.push(MenuEntry::Sep);
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
            }
            (*x, *y, 260.0, true)
        }
        ActiveMenu::SidebarContext { x, y, item_id, show_more } => {
            let found_target = item_id.as_ref().and_then(|id| {
                app.sidebar_groups
                    .iter()
                    .flat_map(|(_, grp)| grp.iter())
                    .find(|i| &i.id == id)
                    .map(|i| (i.id.clone(), i.target.clone()))
            });
            match found_target {
                Some((id, SidebarTarget::Path(p))) => {
                    let is_drive = id.starts_with("drive-");
                    let is_pinned_sb = id.starts_with("pin-sb-");
                    let remove_lbl = if is_pinned_sb { "Unpin from sidebar" } else { "Remove from sidebar" };
                    let remove_icon = if is_pinned_sb { theme::icons::UNPIN } else { theme::icons::CLOSE };
                    let drive_info = if is_drive {
                        let p_trim = p.to_string_lossy();
                        let p_clean = p_trim.trim_end_matches(['\\', '/']);
                        app.places
                            .drives
                            .iter()
                            .find(|d| {
                                d.path.to_string_lossy().trim_end_matches(['\\', '/']).eq_ignore_ascii_case(p_clean)
                            })
                            .map(|d| (d.is_ejectable, d.kind))
                    } else {
                        None
                    };
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open", "", HitAction::SidebarSelect(id.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_NEW_WINDOW), None, "Open in new tab", "", HitAction::CtxOpenInNewTab(p.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SPLIT), None, "Open in new pane", "", HitAction::CtxOpenInNewPane(p.clone()))));
                    if let Some((is_ejectable, kind)) = drive_info {
                        if is_ejectable {
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::DRIVE), None, "Eject", "", HitAction::CtxEjectDrive(p.clone()))));
                        }
                        if kind == crate::fs::DriveKind::Network {
                            let letter = p.to_string_lossy().trim_end_matches('\\').to_string();
                            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Disconnect", "", HitAction::NetworkDisconnect(letter))));
                        }
                    }
                    items.push(MenuEntry::Row(MenuRow::simple(Some(remove_icon), None, remove_lbl, "", HitAction::CtxRemoveSidebar { id, path: Some(p.clone()) })));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy as path", "", HitAction::CtxHomeCopyPath(p.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "", HitAction::CtxHomeProperties(p.clone()))));
                    let target = if is_drive {
                        crate::fs::shell_verbs::ShellVerbTarget::Drive(p.clone())
                    } else {
                        crate::fs::shell_verbs::ShellVerbTarget::Directory(p.clone())
                    };
                    let _ = push_verbs(app, &mut items, target);
                    items.push(MenuEntry::Sep);
                    if *show_more {
                        let qa_row = if is_pinned_in_quick_access(&app.places, &app.settings, &p) {
                            MenuEntry::Row(MenuRow::simple(Some(theme::icons::UNPIN), None, "Unpin from Quick access", "", HitAction::CtxUnpinQuickAccess(p.clone())))
                        } else {
                            MenuEntry::Row(MenuRow::simple(Some(theme::icons::PIN), None, "Pin to Quick access", "", HitAction::CtxPinQuickAccess(p.clone())))
                        };
                        let mut more_items = Vec::new();
                        if let Some((_is_ejectable, kind)) = drive_info {
                            more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Disk Cleanup...", "", HitAction::CtxDiskCleanup(p.clone()))));
                            if !crate::fs::ops::is_system_drive(&p)
                                && kind != crate::fs::DriveKind::Optical
                                && kind != crate::fs::DriveKind::Network
                            {
                                more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::DRIVE), None, "Format...", "", HitAction::CtxFormatDrive(p.clone()))));
                            }
                            more_items.push(MenuEntry::Sep);
                        }
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy quoted path", "", HitAction::CtxCopyQuotedPath(p.clone()))));
                        more_items.push(MenuEntry::Row(MenuRow::bmp("app:powershell", Some(theme::icons::CODE), None, "Open PowerShell here", "", HitAction::CtxOpenPowerShell(p.clone()))));
                        more_items.push(qa_row);
                        more_items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::INFO), None, "Properties", "", HitAction::CtxHomeProperties(p))));
                        flyout = Some((items.len(), more_items));
                    }
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::MORE), None, "More options", "›", HitAction::CtxToggleMoreMenu)));
                }
                Some((id, SidebarTarget::LaunchCloud { name, provider, exe })) => {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOUD), None, format!("Start {name}"), "", HitAction::LaunchCloud { name, provider, exe })));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Remove from sidebar", "", HitAction::CtxRemoveSidebar { id, path: None })));
                }
                Some((id, SidebarTarget::RecycleBin)) => {
                    items.push(MenuEntry::Row(MenuRow::bmp("nav:trash", Some(theme::icons::TRASH), None, "Open Recycle Bin", "", HitAction::SidebarSelect(id.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Remove from sidebar", "", HitAction::CtxRemoveSidebar { id, path: None })));
                    items.push(MenuEntry::Sep);
                    items.push(MenuEntry::Row(MenuRow { dot: None, icon: Some(theme::icons::TRASH), icon_bmp: None, icon_color: Some(theme::ACCENT_RED), label: "Empty Recycle Bin".into(), right: "", action: HitAction::ToolbarEmptyRecycle, danger: true }));
                }
                Some((id, SidebarTarget::Network)) => {
                    items.push(MenuEntry::Row(MenuRow::bmp("stock:network", Some(theme::icons::GLOBE), None, "Open Network", "", HitAction::SidebarSelect(id.clone()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::MAP_DRIVE), None, "Connect Share...", "", HitAction::OpenNetworkConnectModal)));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GLOBE), Some(theme::ACCENT_CYAN), "Connect FTP / FTPS...", "", HitAction::OpenFtpConnectModal)));
                    items.push(MenuEntry::Sep);
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Remove from sidebar", "", HitAction::CtxRemoveSidebar { id, path: None })));
                }
                Some((id, _)) => {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open", "", HitAction::SidebarSelect(id.clone()))));
                    if id != "home" {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Remove from sidebar", "", HitAction::CtxRemoveSidebar { id, path: None })));
                    }
                    items.push(MenuEntry::Sep);
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
                }
                None => {
                    let toggle_ic = if app.sidebar_collapsed { theme::icons::PANEL_LEFT_OPEN } else { theme::icons::PANEL_LEFT_CLOSE };
                    items.push(MenuEntry::Row(MenuRow::bmp("nav:home", Some(theme::icons::HOME), Some(theme::ACCENT_CYAN), "Go to Home", "", HitAction::SidebarSelect("home".into()))));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(toggle_ic), None, "Toggle Sidebar", "", HitAction::SidebarToggle)));
                    if !app.settings.hidden_sidebar_ids.is_empty() {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Restore default sidebar items", "", HitAction::CtxRestoreDefaultSidebar)));
                    }
                    items.push(MenuEntry::Sep);
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
                }
            }
            (*x, *y, 252.0, true)
        }
        ActiveMenu::TabContext { x, y, tab_id } => {
            let tid = *tab_id;
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PLUS), None, "New Tab", "Ctrl+T", HitAction::TabNew)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COPY), None, "Duplicate Tab", "", HitAction::CtxTabDuplicate(tid))));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::OPEN_NEW_WINDOW), None, "Tear off to new window", "", HitAction::TearOffTab(tid))));
            if app.tabs.len() > 1 {
                items.push(MenuEntry::Sep);
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLOSE), None, "Close Tab", "Ctrl+W", HitAction::TabClose(tid))));
                items.push(MenuEntry::Row(MenuRow::simple(None, None, "Close Other Tabs", "", HitAction::CtxTabCloseOthers(tid))));
                items.push(MenuEntry::Row(MenuRow::simple(None, None, "Close Tabs to Right", "", HitAction::CtxTabCloseRight(tid))));
            }
            (*x, *y, 218.0, true)
        }
        ActiveMenu::ToolbarContext { x, y } => {
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy current path", "", HitAction::CopyCurrentPath)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PASTE), None, "Paste and go", "", HitAction::AddressPasteAndGo)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Refresh", "F5", HitAction::NavRefresh)));
            items.push(MenuEntry::Row(term_row(app, "Open Terminal Here", "Ctrl+`", HitAction::CtxOpenTerminal)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PLUS), None, "New Tab", "Ctrl+T", HitAction::TabNew)));
            items.push(MenuEntry::Sep);
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
            (*x, *y, 216.0, true)
        }
        ActiveMenu::AddressContext { x, y, editing } => {
            if *editing {
                let has_sel = app.path_input.selection_range().is_some();
                if has_sel {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CUT), None, "Cut", "Ctrl+X", HitAction::AddressCutText)));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::COPY), None, "Copy", "Ctrl+C", HitAction::AddressCopyText)));
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PASTE), None, "Paste", "Ctrl+V", HitAction::AddressPasteText)));
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CHEVRON_RIGHT), None, "Paste and go", "", HitAction::AddressPasteAndGo)));
                items.push(MenuEntry::Sep);
                items.push(MenuEntry::Row(MenuRow::simple(None, None, "Select all", "Ctrl+A", HitAction::AddressSelectAll)));
            } else {
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy current path", "", HitAction::CopyCurrentPath)));
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PASTE), None, "Paste and go", "", HitAction::AddressPasteAndGo)));
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::RENAME), None, "Edit address", "Ctrl+L", HitAction::AddressBarEdit)));
            }
            (*x, *y, 216.0, true)
        }
    };

    let row_h = 28.0;
    let strip_h = 34.0;
    let tag_h = 30.0;
    let sep_h = 9.0;
    let pad_v = 6.0;
    let total_h: f32 = pad_v * 2.0
        + items
            .iter()
            .map(|e| match e {
                MenuEntry::ActionStrip(_) => strip_h,
                MenuEntry::TagStrip(_) => tag_h,
                MenuEntry::Row(_) => row_h,
                MenuEntry::Sep => sep_h,
            })
            .sum::<f32>();

    let menu_w = (menu_w as f32).min((win.w - 16.0).max(180.0));
    let total_h = total_h.min((win.h - 16.0).max(80.0));
    if is_context_menu {
        (mx, my) = compute_context_menu_origin(mx, my, menu_w, total_h, win.w, win.h, 8.0);
    } else {
        mx = mx.clamp(8.0, (win.w - menu_w - 8.0).max(8.0));
        my = my.clamp(8.0, (win.h - total_h - 8.0).max(8.0));
    }

    let menu_t = menu_anim_t(app);
    let anim_dy = 4.0 * (1.0 - menu_t);
    let menu_r = Rect::new(mx, my + anim_dy, menu_w, total_h);
    app.ctx_menu_parent_rect = menu_r;
    push_hit(app, win, HitAction::MenuDismiss, CursorKind::Arrow, None);
    let menu_guard = gfx.push_opacity_scale(menu_r.x + menu_r.w * 0.5, menu_r.y + menu_r.h * 0.5, 1.0, menu_t);
    gfx.fill_rounded_rect(menu_r, 10.0, pal.bg_menu);
    gfx.stroke_rounded_rect(menu_r, 10.0, pal.border_menu, 1.0);
    push_hit(app, menu_r, HitAction::Noop, CursorKind::Arrow, None);
    gfx.push_clip(menu_r);

    let has_any_dot = items.iter().any(|e| matches!(e, MenuEntry::Row(r) if r.dot.is_some()));
    let has_any_icon = items.iter().any(|e| matches!(e, MenuEntry::Row(r) if r.icon.is_some() || r.icon_bmp.is_some()));

    let mut cy = menu_r.y + pad_v;
    let mut flyout_row_y = menu_r.y;
    let flyout_anchor_idx = flyout.as_ref().map(|(idx, _)| *idx);
    for (entry_idx, entry) in items.into_iter().enumerate() {
        let is_flyout_parent = flyout_anchor_idx == Some(entry_idx);
        if is_flyout_parent {
            flyout_row_y = cy;
        }
        match entry {
            MenuEntry::ActionStrip(btns) => {
                let n = btns.len().max(1) as f32;
                let inner_x = menu_r.x + 8.0;
                let inner_w = menu_r.w - 16.0;
                let slot_w = inner_w / n;
                for (i, b) in btns.into_iter().enumerate() {
                    let br = Rect::new(inner_x + i as f32 * slot_w + (slot_w - 34.0) * 0.5, cy + 2.0, 34.0, strip_h - 4.0);
                    let hov = menu_hovered(app, br);
                    let press = menu_pressed(app, br);
                    if let Some(bg) = interactive_bg(hov, press, false, b.danger, pal) {
                        gfx.fill_rounded_rect(br, 6.0, bg);
                    }
                    let icol = if (hov || press) && b.danger {
                        theme::ACCENT_RED
                    } else if hov || press {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    };
                    gfx.draw_text(b.icon, br, FontKey::Icon14, icol, TextAlign::Center);
                    push_hit(app, br, b.action, CursorKind::Pointer, Some(b.tip));
                }
                cy += strip_h;
            }
            MenuEntry::TagStrip(active_tag) => {
                let rr = Rect::new(menu_r.x + 5.0, cy, menu_r.w - 10.0, tag_h);
                gfx.draw_text("Tags", Rect::new(rr.x + 9.0, rr.y, 46.0, rr.h), FontKey::Ui12, pal.text_muted, TextAlign::Left);
                let mut tx = rr.x + rr.w - (FileTag::ALL.len() as f32 * 24.0) - 4.0;
                for &t in &FileTag::ALL {
                    let active = active_tag == Some(t);
                    let pill = Rect::new(tx, rr.y + 4.0, 22.0, 22.0);
                    if active {
                        gfx.fill_rounded_rect(pill, 11.0, pal.bg_nav_active);
                        gfx.stroke_rounded_rect(pill, 11.0, t.color(), 1.2);
                    } else if menu_pressed(app, pill) {
                        gfx.fill_rounded_rect(pill, 11.0, pal.bg_pressed);
                    } else if menu_hovered(app, pill) {
                        gfx.fill_rounded_rect(pill, 11.0, pal.bg_hover);
                    }
                    gfx.fill_rounded_rect(Rect::new(pill.x + 6.0, pill.y + 6.0, 10.0, 10.0), 5.0, t.color());
                    push_hit(app, pill, HitAction::CtxSetTag(if active { None } else { Some(t) }), CursorKind::Pointer, Some(t.name()));
                    tx += 24.0;
                }
                cy += tag_h;
            }
            MenuEntry::Sep => {
                gfx.draw_line(
                    menu_r.x + 10.0,
                    cy + sep_h * 0.5,
                    menu_r.x + menu_r.w - 10.0,
                    cy + sep_h * 0.5,
                    pal.border_subtle,
                    1.0,
                );
                cy += sep_h;
            }
            MenuEntry::Row(row) => {
                let rr = Rect::new(menu_r.x + 5.0, cy, menu_r.w - 10.0, row_h);
                let press = menu_pressed(app, rr);
                let hov = menu_hovered(app, rr) || is_flyout_parent;
                if let Some(bg) = interactive_bg(hov, press, false, row.danger, pal) {
                    gfx.fill_rounded_rect(rr, 6.0, bg);
                }

                let mut tx = rr.x + 9.0;
                if has_any_dot {
                    if row.dot == Some(true) {
                        draw_ui_checkmark(
                            gfx,
                            Rect::new(tx - 0.5, rr.y + (rr.h - 10.0) * 0.5, 10.0, 10.0),
                            pal.text_primary,
                            1.5,
                        );
                    }
                    tx += 16.0;
                }
                if has_any_icon {
                    let icol = row.icon_color.unwrap_or(if hov { pal.text_primary } else { pal.text_secondary });
                    let icon_box = Rect::new(tx, rr.y, 16.0, rr.h);
                    match row.action {
                        HitAction::MenuSplitVertical
                        | HitAction::MenuToggleDualPane
                        | HitAction::CtxOpenInNewPane(_) => {
                            let b = Rect::new(icon_box.x + 1.0, icon_box.y + (icon_box.h - 11.0) * 0.5, 14.0, 11.0);
                            gfx.stroke_rounded_rect(b, 2.0, icol, 1.1);
                            let mx = b.x + b.w * 0.5;
                            gfx.draw_line(mx, b.y + 1.0, mx, b.y + b.h - 1.0, icol, 1.1);
                        }
                        HitAction::MenuSplitHorizontal => {
                            let b = Rect::new(icon_box.x + 1.0, icon_box.y + (icon_box.h - 11.0) * 0.5, 14.0, 11.0);
                            gfx.stroke_rounded_rect(b, 2.0, icol, 1.1);
                            let my = b.y + b.h * 0.5;
                            gfx.draw_line(b.x + 1.0, my, b.x + b.w - 1.0, my, icol, 1.1);
                        }
                        HitAction::SidebarToggle => {
                            draw_sidebar_toggle_icon(gfx, icon_box, app.sidebar_collapsed, icol);
                        }
                        HitAction::MenuGitCloneModal => {
                            draw_git_branch_icon(gfx, Rect::new(icon_box.x + 1.0, icon_box.y + (icon_box.h - 14.0) * 0.5, 14.0, 14.0), icol);
                        }
                        HitAction::CtxEjectDrive(_) => {
                            draw_eject_icon(gfx, Rect::new(icon_box.x + 1.0, icon_box.y + (icon_box.h - 14.0) * 0.5, 14.0, 14.0), icol);
                        }
                        _ => {
                            if let Some(key) = row.icon_bmp.as_deref() {
                                if let Some(bmp) = app.icon_cache.get(key) {
                                    app.touch_icon_lru(key);
                                    let dst = Rect::new(icon_box.x, icon_box.y + (icon_box.h - 16.0) * 0.5, 16.0, 16.0);
                                    draw_bitmap_fit(gfx, bmp, dst, 1.0);
                                } else if let Some(ic) = row.icon {
                                    gfx.draw_text(ic, icon_box, FontKey::Icon12, icol, TextAlign::Center);
                                }
                            } else if let Some(ic) = row.icon {
                                gfx.draw_text(ic, icon_box, FontKey::Icon12, icol, TextAlign::Center);
                            }
                        }
                    }
                    tx += 24.0;
                }
                let text_col = if row.danger {
                    theme::ACCENT_RED
                } else if hov {
                    pal.text_primary
                } else {
                    pal.text_body
                };
                let right_w = if row.right.is_empty() {
                    0.0
                } else {
                    (gfx.measure_text(row.right, FontKey::Mono11) + 10.0).min(86.0)
                };
                gfx.draw_text(&row.label, Rect::new(tx, rr.y, (rr.x + rr.w - tx - right_w - 8.0).max(20.0), rr.h), FontKey::Ui12, text_col, TextAlign::Left);
                if !row.right.is_empty() {
                    gfx.draw_text(row.right, Rect::new(rr.x + rr.w - right_w - 8.0, rr.y, right_w, rr.h), FontKey::Mono11, pal.text_dim, TextAlign::Right);
                }

                push_hit(app, rr, row.action, CursorKind::Pointer, None);
                cy += row_h;
            }
        }
    }
    gfx.pop_clip();
    gfx.pop_opacity_scale(menu_guard);

    if let Some((_, sub_items)) = flyout {
        let has_shortcuts = sub_items.iter().any(|e| matches!(e, MenuEntry::Row(r) if !r.right.is_empty()));
        let sub_w: f32 = if has_shortcuts { 268.0 } else { 228.0 };
        let sub_w = sub_w.min((win.w - 16.0).max(160.0));
        let sub_h: f32 = pad_v * 2.0
            + sub_items
                .iter()
                .map(|e| match e {
                    MenuEntry::Sep => sep_h,
                    _ => row_h,
                })
                .sum::<f32>();

        let sx = if menu_r.x + menu_r.w + sub_w + 8.0 <= win.w {
            menu_r.x + menu_r.w - 4.0
        } else {
            (menu_r.x - sub_w + 4.0).max(8.0)
        };
        let sy = (flyout_row_y - pad_v).clamp(8.0, (win.h - sub_h - 8.0).max(8.0));
        let sub_r = Rect::new(sx, sy, sub_w, sub_h);
        app.ctx_menu_sub_rect = sub_r;
        gfx.fill_rounded_rect(sub_r, 10.0, pal.bg_menu);
        gfx.stroke_rounded_rect(sub_r, 10.0, pal.border_menu, 1.0);
        push_hit(app, sub_r, HitAction::Noop, CursorKind::Arrow, None);

        let mut scy = sub_r.y + pad_v;
        for entry in sub_items {
            match entry {
                MenuEntry::Sep => {
                    gfx.draw_line(sub_r.x + 10.0, scy + sep_h * 0.5, sub_r.x + sub_r.w - 10.0, scy + sep_h * 0.5, pal.border_subtle, 1.0);
                    scy += sep_h;
                }
                MenuEntry::Row(row) => {
                    let rr = Rect::new(sub_r.x + 5.0, scy, sub_r.w - 10.0, row_h);
                    let hov = menu_hovered(app, rr);
                    let press = menu_pressed(app, rr);
                    if let Some(bg) = interactive_bg(hov, press, false, row.danger, pal) {
                        gfx.fill_rounded_rect(rr, 6.0, bg);
                    }
                    let icon_box = Rect::new(rr.x + 9.0, rr.y, 16.0, rr.h);
                    let icol = row.icon_color.unwrap_or(if hov { pal.text_primary } else { pal.text_secondary });
                    if let Some(key) = row.icon_bmp.as_deref() {
                        if let Some(bmp) = app.icon_cache.get(key) {
                            app.touch_icon_lru(key);
                            let dst = Rect::new(icon_box.x, icon_box.y + (icon_box.h - 16.0) * 0.5, 16.0, 16.0);
                            draw_bitmap_fit(gfx, bmp, dst, 1.0);
                        } else if let Some(ic) = row.icon {
                            gfx.draw_text(ic, icon_box, FontKey::Icon12, icol, TextAlign::Center);
                        }
                    } else if let Some(ic) = row.icon {
                        gfx.draw_text(ic, icon_box, FontKey::Icon12, icol, TextAlign::Center);
                    }
                    let text_col = if row.danger {
                        theme::ACCENT_RED
                    } else if hov {
                        pal.text_primary
                    } else {
                        pal.text_body
                    };
                    let right_w = if row.right.is_empty() {
                        0.0
                    } else {
                        (gfx.measure_text(row.right, FontKey::Mono11) + 10.0).min(80.0)
                    };
                    gfx.draw_text(
                        &row.label,
                        Rect::new(rr.x + 33.0, rr.y, (rr.w - 41.0 - right_w).max(20.0), rr.h),
                        FontKey::Ui12,
                        text_col,
                        TextAlign::Left,
                    );
                    if !row.right.is_empty() {
                        gfx.draw_text(row.right, Rect::new(rr.x + rr.w - right_w - 8.0, rr.y, right_w, rr.h), FontKey::Mono11, pal.text_dim, TextAlign::Right);
                    }
                    push_hit(app, rr, row.action, CursorKind::Pointer, None);
                    scy += row_h;
                }
                _ => {}
            }
        }
    }
}

fn draw_git_branch_flyout(app: &mut VelumApp, gfx: &Renderer, win: Rect, anchor: Rect, pal: &Palette) {
    let git_opt = app.active_pane().git.clone();
    let branches: Vec<_> = git_opt
        .as_ref()
        .map(|g| {
            g.branches
                .iter()
                .filter(|b| b.is_remote == app.git_branch_tab_remotes)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let mut foot_btns: Vec<(&str, &str, HitAction)> = vec![
        (theme::icons::SYNC, "Fetch", HitAction::StatusGitFetch),
        (theme::icons::DOWNLOAD, "Pull", HitAction::StatusGitPull),
        (theme::icons::UPLOAD, "Push", HitAction::StatusGitPush),
    ];
    let mut status_summary = String::new();
    let mut show_commit_btn = false;
    if let Some(ref git) = git_opt {
        let mut s_parts = Vec::new();
        if git.staged_count > 0 {
            s_parts.push(format!("{} staged", git.staged_count));
        }
        if git.modified_count > 0 {
            s_parts.push(format!("{} modified", git.modified_count));
        }
        if git.untracked_count > 0 {
            s_parts.push(format!("{} untracked", git.untracked_count));
        }
        if git.ahead > 0 {
            s_parts.push(format!("↑{}", git.ahead));
        }
        if git.behind > 0 {
            s_parts.push(format!("↓{}", git.behind));
        }
        status_summary = s_parts.join(" · ");
        if git.modified_count + git.untracked_count > 0 {
            foot_btns.push((theme::icons::PLUS, "Stage", HitAction::StatusGitStageAll));
        }
        if git.staged_count + git.modified_count + git.untracked_count > 0 {
            show_commit_btn = true;
        }
    }

    let foot_btn_widths: Vec<f32> = foot_btns
        .iter()
        .map(|(_, lbl, _)| gfx.measure_text(lbl, FontKey::Ui115) + 28.0)
        .collect();
    let commit_w = if show_commit_btn {
        gfx.measure_text("Commit", FontKey::Ui115) + 30.0
    } else {
        0.0
    };
    let foot_req_w = foot_btn_widths.iter().sum::<f32>()
        + (foot_btn_widths.len().saturating_sub(1) as f32) * 4.0
        + if show_commit_btn { commit_w + 14.0 } else { 0.0 }
        + 22.0;

    let total_branches = branches.len();
    let max_scroll = total_branches.saturating_sub(9);
    let scroll_off = app.git_branch_scroll.min(max_scroll);
    app.git_branch_scroll = scroll_off;
    let visible_rows = total_branches.clamp(1, 9);
    let menu_w = foot_req_w.max(356.0).min((win.w - 16.0).max(260.0));
    let header_h = 36.0;
    let row_h = 30.0;
    let has_git_extras = git_opt
        .as_ref()
        .is_some_and(|g| g.remote_web_url.is_some() || g.stash_count > 0 || !g.changed_entries.is_empty());
    let summary_h = if !status_summary.is_empty() || has_git_extras { 28.0 } else { 0.0 };
    let footer_h = 40.0;
    let total_h = header_h + 6.0 + visible_rows as f32 * row_h + 6.0 + summary_h + footer_h;

    let mx = (anchor.x + anchor.w - menu_w).clamp(8.0, (win.w - menu_w - 8.0).max(8.0));
    let my = (anchor.y - total_h - 6.0).clamp(8.0, (win.h - total_h - 8.0).max(8.0));
    let menu_r = Rect::new(mx, my, menu_w, total_h);

    push_hit(app, win, HitAction::MenuDismiss, CursorKind::Arrow, None);
    gfx.fill_rounded_rect(menu_r, 10.0, pal.bg_menu);
    gfx.stroke_rounded_rect(menu_r, 10.0, pal.border_menu, 1.0);
    push_hit(app, menu_r, HitAction::Noop, CursorKind::Arrow, None);

    let locals_w = gfx.measure_text("Locals", FontKey::Ui12) + 14.0;
    let remotes_w = gfx.measure_text("Remotes", FontKey::Ui12) + 14.0;
    let locals_r = Rect::new(menu_r.x + 10.0, menu_r.y + 4.0, locals_w, header_h - 4.0);
    let remotes_r = Rect::new(locals_r.x + locals_w + 4.0, menu_r.y + 4.0, remotes_w, header_h - 4.0);

    let loc_active = !app.git_branch_tab_remotes;
    let rem_active = app.git_branch_tab_remotes;
    let loc_hov = menu_hovered(app, locals_r);
    let rem_hov = menu_hovered(app, remotes_r);
    gfx.draw_text(
        "Locals",
        locals_r,
        FontKey::Ui12,
        if loc_active || loc_hov { pal.text_primary } else { pal.text_muted },
        TextAlign::Center,
    );
    if loc_active {
        gfx.fill_rect(
            Rect::new(locals_r.x + 6.0, menu_r.y + header_h - 1.5, locals_r.w - 12.0, 1.5),
            pal.text_primary.with_alpha(0.82),
        );
    }
    push_hit(app, locals_r, HitAction::MenuGitTab(false), CursorKind::Pointer, None);

    gfx.draw_text(
        "Remotes",
        remotes_r,
        FontKey::Ui12,
        if rem_active || rem_hov { pal.text_primary } else { pal.text_muted },
        TextAlign::Center,
    );
    if rem_active {
        gfx.fill_rect(
            Rect::new(remotes_r.x + 6.0, menu_r.y + header_h - 1.5, remotes_r.w - 12.0, 1.5),
            pal.text_primary.with_alpha(0.82),
        );
    }
    push_hit(app, remotes_r, HitAction::MenuGitTab(true), CursorKind::Pointer, None);

    let create_lbl = "New branch";
    let create_w = gfx.measure_text(create_lbl, FontKey::Ui115) + 26.0;
    let create_r = Rect::new(menu_r.x + menu_r.w - create_w - 8.0, menu_r.y + 6.0, create_w, 24.0);
    let create_hov = menu_hovered(app, create_r);
    let create_press = menu_pressed(app, create_r);
    if let Some(bg) = interactive_bg(create_hov, create_press, false, false, pal) {
        gfx.fill_rounded_rect(create_r, 5.0, bg);
    }
    let create_col = if create_hov || create_press { pal.text_primary } else { pal.text_secondary };
    gfx.draw_text(theme::icons::PLUS, Rect::new(create_r.x + 5.0, create_r.y, 12.0, create_r.h), FontKey::Icon10, create_col, TextAlign::Center);
    gfx.draw_text(create_lbl, Rect::new(create_r.x + 19.0, create_r.y, create_r.w - 22.0, create_r.h), FontKey::Ui115, create_col, TextAlign::Left);
    push_hit(app, create_r, HitAction::MenuCreateBranch, CursorKind::Pointer, None);

    gfx.draw_line(menu_r.x + 1.0, menu_r.y + header_h, menu_r.x + menu_r.w - 1.0, menu_r.y + header_h, pal.border_subtle, 1.0);

    let mut cy = menu_r.y + header_h + 6.0;
    if branches.is_empty() {
        let empty_r = Rect::new(menu_r.x + 12.0, cy, menu_r.w - 24.0, row_h);
        gfx.draw_text(
            if app.git_branch_tab_remotes { "No remote branches" } else { "No local branches" },
            empty_r,
            FontKey::Ui12,
            pal.text_dim,
            TextAlign::Center,
        );
    } else {
        for b in branches.into_iter().skip(scroll_off).take(9) {
            let rr = Rect::new(
                menu_r.x + 6.0,
                cy + 1.0,
                menu_r.w - if max_scroll > 0 { 16.0 } else { 12.0 },
                row_h - 2.0,
            );
            let show_del = !b.is_head && !b.is_remote;
            let show_ops = !b.is_head;
            let mut action_right = rr.x + rr.w - 4.0;
            let del_r = Rect::new(action_right - 22.0, rr.y + 3.0, 22.0, rr.h - 6.0);
            if show_del {
                action_right -= 24.0;
            }
            let rebase_w = 44.0;
            let merge_w = 40.0;
            let rebase_r = Rect::new(action_right - rebase_w, rr.y + 3.0, rebase_w, rr.h - 6.0);
            let merge_r = Rect::new(rebase_r.x - 3.0 - merge_w, rr.y + 3.0, merge_w, rr.h - 6.0);

            let del_hov = show_del && menu_hovered(app, del_r);
            let del_press = show_del && menu_pressed(app, del_r);
            let rebase_hov = show_ops && menu_hovered(app, rebase_r);
            let rebase_press = show_ops && menu_pressed(app, rebase_r);
            let merge_hov = show_ops && menu_hovered(app, merge_r);
            let merge_press = show_ops && menu_pressed(app, merge_r);
            let any_act_hov = del_hov || del_press || rebase_hov || rebase_press || merge_hov || merge_press;
            let row_hov = !any_act_hov && menu_hovered(app, rr);
            let row_press = !any_act_hov && menu_pressed(app, rr);
            let show_row_actions = show_ops && (row_hov || any_act_hov);

            if b.is_head || row_hov || row_press || any_act_hov {
                gfx.fill_rounded_rect(rr, 5.0, if row_press { pal.bg_pressed } else { pal.bg_hover });
            }

            let icon_col = if b.is_head || row_hov || row_press { pal.text_primary } else { pal.text_muted };
            draw_git_branch_icon(
                gfx,
                Rect::new(rr.x + 9.0, rr.y + (rr.h - 12.0) * 0.5, 12.0, 12.0),
                icon_col,
            );

            let right_reserve = if b.is_head {
                32.0
            } else if show_row_actions {
                merge_w + rebase_w + if show_del { 34.0 } else { 12.0 }
            } else {
                12.0
            };
            let text_w = (rr.w - 28.0 - right_reserve).max(30.0);
            gfx.draw_text(
                &b.name,
                Rect::new(rr.x + 27.0, rr.y, text_w, rr.h),
                FontKey::Ui12,
                if b.is_head || row_hov || row_press { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            push_hit(app, rr, HitAction::MenuSwitchBranch(b.name.clone(), b.is_remote), CursorKind::Pointer, None);

            if b.is_head {
                let cx = rr.x + rr.w - 15.0;
                let cy = rr.y + rr.h * 0.5;
                gfx.stroke_polyline(
                    &[(cx - 4.0, cy + 0.2), (cx - 1.3, cy + 3.0), (cx + 4.2, cy - 2.8)],
                    pal.text_secondary,
                    1.1,
                );
            } else if show_row_actions {
                if let Some(bg) = interactive_bg(merge_hov, merge_press, false, false, pal) {
                    gfx.fill_rounded_rect(merge_r, 4.0, bg);
                }
                gfx.draw_text(
                    "Merge",
                    merge_r,
                    FontKey::Ui105Semi,
                    if merge_hov || merge_press { theme::ACCENT_CYAN } else { pal.text_secondary },
                    TextAlign::Center,
                );
                push_hit(app, merge_r, HitAction::GitMergeBranch(b.name.clone()), CursorKind::Pointer, Some("Merge branch into HEAD"));

                if let Some(bg) = interactive_bg(rebase_hov, rebase_press, false, false, pal) {
                    gfx.fill_rounded_rect(rebase_r, 4.0, bg);
                }
                gfx.draw_text(
                    "Rebase",
                    rebase_r,
                    FontKey::Ui105Semi,
                    if rebase_hov || rebase_press { theme::ACCENT_AMBER } else { pal.text_secondary },
                    TextAlign::Center,
                );
                push_hit(app, rebase_r, HitAction::GitRebaseBranch(b.name.clone()), CursorKind::Pointer, Some("Rebase HEAD onto branch"));

                if show_del {
                    if let Some(bg) = interactive_bg(del_hov, del_press, false, true, pal) {
                        gfx.fill_rounded_rect(del_r, 4.0, bg);
                    }
                    gfx.draw_text(
                        theme::icons::TRASH,
                        del_r,
                        FontKey::Icon10,
                        if del_hov || del_press { theme::ACCENT_RED } else { pal.text_dim },
                        TextAlign::Center,
                    );
                    push_hit(app, del_r, HitAction::MenuDeleteBranch(b.name.clone()), CursorKind::Pointer, Some("Delete branch"));
                }
            }

            cy += row_h;
        }
        if max_scroll > 0 {
            let track_y = menu_r.y + header_h + 6.0;
            let track_h = 9.0 * row_h;
            let ratio = 9.0 / total_branches as f32;
            let thumb_h = (track_h * ratio).max(20.0);
            let prog = scroll_off as f32 / max_scroll as f32;
            let thumb_y = track_y + prog * (track_h - thumb_h);
            gfx.fill_rounded_rect(
                Rect::new(menu_r.x + menu_r.w - 6.0, thumb_y + 2.0, 3.0, (thumb_h - 4.0).max(8.0)),
                1.5,
                pal.scrollbar_thumb,
            );
        }
    }

    if summary_h > 0.0 {
        let sum_y = menu_r.y + menu_r.h - footer_h - summary_h;
        gfx.draw_line(menu_r.x + 1.0, sum_y, menu_r.x + menu_r.w - 1.0, sum_y, pal.border_subtle, 1.0);
        let mut right_x = menu_r.x + menu_r.w - 8.0;
        if let Some(ref git) = git_opt {
            if let Some(ref url) = git.remote_web_url {
                let lbl = format!("{} ↗", remote_host_label(url));
                let w = gfx.measure_text(&lbl, FontKey::Ui11) + 12.0;
                let r = Rect::new(right_x - w, sum_y + 3.0, w, summary_h - 6.0);
                let hov = menu_hovered(app, r);
                if hov {
                    gfx.fill_rounded_rect(r, 4.0, pal.bg_hover);
                }
                gfx.draw_text(&lbl, r, FontKey::Ui11, if hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                push_hit(app, r, HitAction::GitOpenRemote, CursorKind::Pointer, None);
                right_x -= w + 4.0;
            }
            if git.stash_count > 0 {
                let lbl = format!("Pop ({})", git.stash_count);
                let w = gfx.measure_text(&lbl, FontKey::Ui11) + 12.0;
                let r = Rect::new(right_x - w, sum_y + 3.0, w, summary_h - 6.0);
                let hov = menu_hovered(app, r);
                if hov {
                    gfx.fill_rounded_rect(r, 4.0, pal.bg_hover);
                }
                gfx.draw_text(&lbl, r, FontKey::Ui11, if hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                push_hit(app, r, HitAction::GitStashPop, CursorKind::Pointer, None);
                right_x -= w + 4.0;
            }
            if !git.changed_entries.is_empty() {
                let w = gfx.measure_text("Stash", FontKey::Ui11) + 12.0;
                let r = Rect::new(right_x - w, sum_y + 3.0, w, summary_h - 6.0);
                let hov = menu_hovered(app, r);
                if hov {
                    gfx.fill_rounded_rect(r, 4.0, pal.bg_hover);
                }
                gfx.draw_text("Stash", r, FontKey::Ui11, if hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                push_hit(app, r, HitAction::GitStashPush, CursorKind::Pointer, None);
                right_x -= w + 4.0;
            }
        }
        let sum_w = (right_x - (menu_r.x + 12.0) - 4.0).max(20.0);
        if !status_summary.is_empty() {
            gfx.draw_text(
                &status_summary,
                Rect::new(menu_r.x + 12.0, sum_y, sum_w, summary_h),
                FontKey::Ui11,
                pal.text_muted,
                TextAlign::Left,
            );
        }
    }

    let foot_y = menu_r.y + menu_r.h - footer_h;
    gfx.draw_line(menu_r.x + 1.0, foot_y, menu_r.x + menu_r.w - 1.0, foot_y, pal.border_subtle, 1.0);

    let max_left_x = if show_commit_btn {
        menu_r.x + menu_r.w - 10.0 - commit_w - 8.0
    } else {
        menu_r.x + menu_r.w - 10.0
    };
    let mut fx = menu_r.x + 10.0;
    for ((icon, label, act), w) in foot_btns.into_iter().zip(foot_btn_widths.into_iter()) {
        if fx + w > max_left_x {
            break;
        }
        let r = Rect::new(fx, foot_y + 7.0, w, footer_h - 14.0);
        let hov = menu_hovered(app, r);
        let press = menu_pressed(app, r);
        if let Some(bg) = interactive_bg(hov, press, false, false, pal) {
            gfx.fill_rounded_rect(r, 6.0, bg);
        }
        let col = if hov || press { pal.text_primary } else { pal.text_secondary };
        gfx.draw_text(icon, Rect::new(r.x + 7.0, r.y, 12.0, r.h), FontKey::Icon10, col, TextAlign::Center);
        gfx.draw_text(label, Rect::new(r.x + 21.0, r.y, r.w - 26.0, r.h), FontKey::Ui115, col, TextAlign::Left);
        push_hit(app, r, act, CursorKind::Pointer, None);
        fx += w + 4.0;
    }

    if show_commit_btn {
        let cr = Rect::new(menu_r.x + menu_r.w - 10.0 - commit_w, foot_y + 7.0, commit_w, footer_h - 14.0);
        let hov = menu_hovered(app, cr);
        let press = menu_pressed(app, cr);
        let (bg, fg) = primary_btn_colors(hov, press, pal);
        gfx.fill_rounded_rect(cr, 6.0, bg);
        draw_ui_checkmark(gfx, Rect::new(cr.x + 8.0, cr.y + (cr.h - 10.0) * 0.5, 10.0, 10.0), fg, 1.5);
        gfx.draw_text("Commit", Rect::new(cr.x + 21.0, cr.y, cr.w - 26.0, cr.h), FontKey::Ui115, fg, TextAlign::Left);
        push_hit(app, cr, HitAction::StatusGitCommitModal, CursorKind::Pointer, None);
    }
}

fn primary_btn_colors(hov: bool, pressed: bool, pal: &Palette) -> (Color, Color) {
    if pal.is_dark {
        (
            if pressed {
                Color::rgb(0xD2, 0xD5, 0xDB)
            } else if hov {
                Color::rgb(0xE8, 0xE9, 0xEC)
            } else {
                Color::rgb(0xFF, 0xFF, 0xFF)
            },
            Color::rgb(0x18, 0x19, 0x1C),
        )
    } else {
        (
            if pressed {
                Color::rgb(0x36, 0x36, 0x3B)
            } else if hov {
                Color::rgb(0x27, 0x27, 0x2A)
            } else {
                Color::rgb(0x18, 0x18, 0x1B)
            },
            Color::rgb(0xFF, 0xFF, 0xFF),
        )
    }
}

fn draw_ui_checkmark(gfx: &Renderer, rect: Rect, color: Color, stroke_w: f32) {
    let s = rect.w.min(rect.h);
    let x0 = rect.x + (rect.w - s) * 0.5;
    let y0 = rect.y + (rect.h - s) * 0.5;
    let ax = x0 + s * (2.5 / 12.0);
    let ay = y0 + s * (6.2 / 12.0);
    let bx = x0 + s * (4.8 / 12.0);
    let by = y0 + s * (8.5 / 12.0);
    let cx = x0 + s * (9.5 / 12.0);
    let cy = y0 + s * (3.5 / 12.0);
    gfx.draw_round_line(ax, ay, bx, by, color, stroke_w);
    gfx.draw_round_line(bx, by, cx, cy, color, stroke_w);
}

fn draw_ui_checkbox(gfx: &Renderer, box_rect: Rect, checked: bool, hovered: bool, pal: &Palette) {
    if checked {
        let fill = if pal.is_dark { Color::rgb(0xFF, 0xFF, 0xFF) } else { Color::rgb(0x18, 0x18, 0x1B) };
        let fg = if pal.is_dark { Color::rgb(0x1A, 0x1B, 0x1E) } else { Color::rgb(0xFF, 0xFF, 0xFF) };
        gfx.fill_rounded_rect(box_rect, 4.0, fill);
        draw_ui_checkmark(gfx, box_rect.inset(2.0, 2.0), fg, 1.65);
    } else {
        let stroke = if hovered {
            pal.border_focus
        } else if pal.is_dark {
            Color::rgba(255, 255, 255, 0.30)
        } else {
            Color::rgba(0, 0, 0, 0.32)
        };
        gfx.stroke_rounded_rect(box_rect, 4.0, stroke, 1.0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiBtnVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

fn draw_ui_button_paint(
    gfx: &Renderer,
    rect: Rect,
    label: &str,
    variant: UiBtnVariant,
    enabled: bool,
    hov: bool,
    pressed: bool,
    pal: &Palette,
) {
    if !enabled {
        let dis_bg = if pal.is_dark {
            Color::rgba(255, 255, 255, 0.05)
        } else {
            Color::rgba(0, 0, 0, 0.04)
        };
        gfx.fill_rounded_rect(rect, 6.0, dis_bg);
        gfx.stroke_rounded_rect(rect, 6.0, pal.border_subtle.with_alpha(0.6), 1.0);
        gfx.draw_text(label, rect, FontKey::Ui12, pal.text_dim.with_alpha(0.75), TextAlign::Center);
        return;
    }

    match variant {
        UiBtnVariant::Primary => {
            let (bg, fg) = primary_btn_colors(hov, pressed, pal);
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        UiBtnVariant::Secondary => {
            let bg = if pal.is_dark {
                if pressed {
                    Color::rgba(0x48, 0x4C, 0x54, 0.95)
                } else if hov {
                    Color::rgba(0x3D, 0x40, 0x47, 0.85)
                } else {
                    Color::rgba(0x32, 0x34, 0x3A, 0.58)
                }
            } else if pressed {
                Color::rgba(0, 0, 0, 0.14)
            } else if hov {
                Color::rgba(0, 0, 0, 0.09)
            } else {
                Color::rgba(0, 0, 0, 0.055)
            };
            let fg = if hov || pressed { pal.text_primary } else { pal.text_secondary };
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        UiBtnVariant::Ghost => {
            if let Some(bg) = interactive_bg(hov, pressed, false, false, pal) {
                gfx.fill_rounded_rect(rect, 6.0, bg);
            }
            let fg = if hov || pressed { pal.text_primary } else { pal.text_secondary };
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        UiBtnVariant::Danger => {
            let bg = if pressed {
                Color::rgb(0xB9, 0x1C, 0x1C)
            } else if hov {
                Color::rgb(0xEF, 0x44, 0x44)
            } else {
                Color::rgb(0xDC, 0x26, 0x26)
            };
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.draw_text(label, rect, FontKey::Ui12, Color::rgb(0xFF, 0xFF, 0xFF), TextAlign::Center);
        }
    }
}

fn draw_ui_button(
    app: &VelumApp,
    gfx: &Renderer,
    rect: Rect,
    label: &str,
    variant: UiBtnVariant,
    enabled: bool,
    pal: &Palette,
) {
    let hov = enabled && modal_hovered(app, rect);
    let press = enabled && modal_pressed(app, rect);
    draw_ui_button_paint(gfx, rect, label, variant, enabled, hov, press, pal);
}

fn draw_ui_button_view(
    app: &VelumApp,
    gfx: &Renderer,
    rect: Rect,
    label: &str,
    variant: UiBtnVariant,
    enabled: bool,
    pal: &Palette,
) {
    let hov = enabled && ui_hovered(app, rect);
    let press = enabled && ui_pressed(app, rect);
    draw_ui_button_paint(gfx, rect, label, variant, enabled, hov, press, pal);
}

fn modal_card_colors(pal: &Palette) -> (Color, Color, Color, Color, Color) {
    if pal.is_dark {
        (
            Color::rgb(0x23, 0x24, 0x28),
            Color::rgb(0x33, 0x35, 0x3A),
            Color::rgb(0x2B, 0x2D, 0x31),
            Color::rgb(0x52, 0x56, 0x5E),
            Color::rgb(0x78, 0x7D, 0x87),
        )
    } else {
        (
            pal.bg_menu,
            pal.border_menu,
            pal.bg_input,
            pal.border_subtle,
            pal.border_focus,
        )
    }
}

fn draw_hotkey_recorder_pill(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    hotkey: &str,
    recording: bool,
    clip_y: Option<(f32, f32)>,
    pal: &Palette,
) {
    let hov = modal_hovered(app, rect);
    let press = modal_pressed(app, rect);
    let fill = if recording {
        pal.bg_selected
    } else if press {
        pal.bg_pressed
    } else if hov {
        pal.bg_hover
    } else {
        pal.bg_input
    };
    let stroke = if recording { pal.border_focus } else { pal.border_subtle };
    gfx.fill_rounded_rect(rect, 6.0, fill);
    gfx.stroke_rounded_rect(rect, 6.0, stroke, 1.0);
    let lbl = if recording { "Press shortcut..." } else { hotkey };
    gfx.draw_text(
        lbl,
        rect.inset(6.0, 0.0),
        if recording { FontKey::Ui11 } else { FontKey::Mono11 },
        if recording || hov { pal.text_primary } else { pal.text_body },
        TextAlign::Center,
    );
    let hit_r = if let Some((hy0, hy1)) = clip_y {
        if hy1 > hy0 {
            Some(Rect::new(rect.x, hy0, rect.w, hy1 - hy0))
        } else {
            None
        }
    } else {
        Some(rect)
    };
    if let Some(hr) = hit_r {
        push_hit(
            app,
            hr,
            HitAction::ToggleSpotlightHotkeyRecord,
            CursorKind::Pointer,
            Some("Click then press your shortcut"),
        );
    }
}

fn draw_modal_shell(
    app: &mut VelumApp,
    gfx: &Renderer,
    win: Rect,
    mw: f32,
    mh: f32,
    title: &str,
    subtitle: Option<&str>,
    pal: &Palette,
) -> Rect {
    let mt = modal_anim_t(app);
    let dy = 5.0 * (1.0 - mt);
    let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5 + dy, mw, mh);
    let (bg, border, _, _, _) = modal_card_colors(pal);
    gfx.fill_rounded_rect(mr, 12.0, bg.with_alpha(bg.a * mt));
    gfx.stroke_rounded_rect(mr, 12.0, border.with_alpha(border.a * mt), 1.0);
    push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);

    gfx.draw_text(title, Rect::new(mr.x + 20.0, mr.y + 16.0, mr.w - 60.0, 20.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
    let close_r = Rect::new(mr.x + mr.w - 38.0, mr.y + 14.0, 24.0, 24.0);
    let c_hov = modal_hovered(app, close_r);
    let c_press = modal_pressed(app, close_r);
    if c_press {
        gfx.fill_rounded_rect(close_r, 6.0, if pal.is_dark { Color::rgba(255, 255, 255, 0.12) } else { pal.bg_pressed });
    } else if c_hov {
        gfx.fill_rounded_rect(close_r, 6.0, if pal.is_dark { Color::rgba(255, 255, 255, 0.06) } else { pal.bg_hover });
    }
    gfx.draw_text(theme::icons::CLOSE, close_r, FontKey::Icon10, if c_hov || c_press { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
    push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);

    if let Some(sub) = subtitle {
        gfx.draw_text(sub, Rect::new(mr.x + 20.0, mr.y + 39.0, mr.w - 40.0, 16.0), FontKey::Ui12, pal.text_muted, TextAlign::Left);
    }
    mr
}

fn draw_active_modal(app: &mut VelumApp, gfx: &Renderer, win: Rect, pal: &Palette) {
    let Some(mut modal) = app.active_modal.take() else {
        return;
    };

    let (backdrop_col, backdrop_mul) = match &modal {
        ActiveModal::Settings { open_progress, closing, .. } => {
            let mul = if !app.animations_enabled() {
                1.0
            } else {
                let p = open_progress.clamp(0.0, 1.0);
                if *closing { p } else { 1.0 - (1.0 - p).powi(3) }
            };
            let scrim = if pal.is_dark {
                Color::rgba(0, 0, 0, 0.64)
            } else {
                Color::rgba(0, 0, 0, 0.48)
            };
            (scrim, mul)
        }
        _ => (pal.bg_modal_backdrop, modal_anim_t(app)),
    };
    gfx.fill_rect(win, backdrop_col.with_alpha(backdrop_col.a * backdrop_mul));
    push_hit(app, win, HitAction::ModalClose, CursorKind::Arrow, None);

    match &mut modal {
        ActiveModal::CommandPalette { input, selected_idx, scroll_offset } => {
            let mw = 600.0f32.min(win.w - 32.0);
            let filtered = app.palette_filtered(input.text.trim());
            let total = filtered.len();
            let max_rows = (((win.h - 96.0).max(72.0)) / 36.0).floor().clamp(2.0, 9.0) as usize;
            let list_rows = total.min(max_rows);
            let mh = (56.0 + (list_rows as f32 * 36.0) + if total == 0 { 42.0 } else { 12.0 }).min((win.h - 24.0).max(120.0));
            let pt = modal_anim_t(app);
            let mr = Rect::new((win.w - mw) * 0.5, (win.h * 0.14).max(12.0).min((win.h - mh - 12.0).max(12.0)) + 5.0 * (1.0 - pt), mw, mh);

            let pal_guard = gfx.push_opacity_scale(mr.x + mr.w * 0.5, mr.y + mr.h * 0.5, 1.0, pt);
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.push_clip(mr);

            let input_box = Rect::new(mr.x + 14.0, mr.y + 10.0, mr.w - 28.0, 36.0);
            gfx.draw_text(">", Rect::new(input_box.x, input_box.y, 18.0, input_box.h), FontKey::Mono12, theme::ACCENT_CYAN, TextAlign::Center);
            let count_lbl = if total == PALETTE_COMMANDS.len() {
                format!("{total} commands")
            } else {
                format!("{total} results")
            };
            let count_w = gfx.measure_text(&count_lbl, FontKey::Ui11) + 12.0;
            gfx.draw_text(
                &count_lbl,
                Rect::new(input_box.x + input_box.w - count_w, input_box.y, count_w, input_box.h),
                FontKey::Ui11,
                pal.text_dim,
                TextAlign::Right,
            );
            input.draw(gfx, Rect::new(input_box.x + 22.0, input_box.y, input_box.w - 28.0 - count_w, input_box.h), FontKey::Ui13, pal);
            gfx.draw_line(mr.x, mr.y + 52.0, mr.x + mr.w, mr.y + 52.0, pal.border_subtle, 1.0);

            if total == 0 {
                gfx.draw_text("No matching commands", Rect::new(mr.x, mr.y + 56.0, mr.w, 34.0), FontKey::Ui125, pal.text_dim, TextAlign::Center);
            } else {
                let start = (*scroll_offset).min(total.saturating_sub(1));
                let mut cy = mr.y + 58.0;
                for (offset_i, &cmd_idx) in filtered.iter().skip(start).take(max_rows).enumerate() {
                    let abs_pos = start + offset_i;
                    let entry = &PALETTE_COMMANDS[cmd_idx];
                    let rr = Rect::new(mr.x + 8.0, cy, mr.w - if total > 9 { 24.0 } else { 16.0 }, 34.0);
                    if *selected_idx == abs_pos {
                        gfx.fill_rounded_rect(rr, 7.0, pal.bg_selected);
                    } else if modal_hovered(app, rr) {
                        gfx.fill_rounded_rect(rr, 7.0, pal.bg_hover);
                    }
                    gfx.draw_text(entry.icon, Rect::new(rr.x + 10.0, rr.y, 18.0, rr.h), FontKey::Icon12, pal.text_secondary, TextAlign::Center);
                    let sc_w = if entry.shortcut.is_empty() {
                        0.0
                    } else {
                        (gfx.measure_text(entry.shortcut, FontKey::Mono11) + 18.0).clamp(42.0, 128.0)
                    };
                    gfx.draw_text(
                        entry.label,
                        Rect::new(rr.x + 36.0, rr.y, (rr.w - 44.0 - sc_w).max(60.0), rr.h),
                        FontKey::Ui125,
                        if *selected_idx == abs_pos { pal.text_primary } else { pal.text_body },
                        TextAlign::Left,
                    );
                    if !entry.shortcut.is_empty() {
                        let cap_r = Rect::new(rr.x + rr.w - sc_w - 4.0, rr.y + 6.0, sc_w, 22.0);
                        gfx.fill_rounded_rect(cap_r, 5.0, pal.bg_input);
                        gfx.stroke_rounded_rect(cap_r, 5.0, pal.border_subtle, 0.8);
                        gfx.draw_text(entry.shortcut, cap_r, FontKey::Mono11, pal.text_secondary, TextAlign::Center);
                    }
                    push_hit(app, rr, HitAction::PaletteItem(cmd_idx), CursorKind::Pointer, None);
                    cy += 36.0;
                }
                if total > max_rows {
                    let sb_rect = Rect::new(mr.x, mr.y + 58.0, mr.w, list_rows as f32 * 36.0);
                    let content_h = total as f32 * 36.0;
                    draw_scrollbar_interactive(
                        app,
                        gfx,
                        sb_rect,
                        content_h,
                        start as f32 * 36.0,
                        Some(ScrollTarget::CommandPalette),
                        pal,
                    );
                }
            }
            gfx.pop_clip();
            gfx.pop_opacity_scale(pal_guard);
        }
        ActiveModal::GitCommit { repo_root: _, input, desc_input, active_field, stage_all, amend, staged_count, unstaged_count } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let show_stage_toggle = *unstaged_count > 0;
            let mh = if show_stage_toggle { 290.0 } else { 266.0 };
            let sub = if *staged_count > 0 && *unstaged_count > 0 {
                format!("{staged_count} staged · {unstaged_count} unstaged")
            } else if *staged_count > 0 {
                format!("{staged_count} staged · 0 unstaged")
            } else {
                format!("0 staged · {unstaged_count} unstaged")
            };
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Commit Changes", Some(&sub), pal);
            let (_, border_dim, inp_bg, inp_border, inp_focus) = modal_card_colors(pal);

            let sum_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mr.w - 40.0, 34.0);
            gfx.fill_rounded_rect(sum_r, 8.0, inp_bg);
            gfx.stroke_rounded_rect(sum_r, 8.0, if *active_field == 0 { inp_focus } else { inp_border }, 1.0);
            input.draw(gfx, sum_r.inset(12.0, 0.0), FontKey::Ui125, pal);
            push_hit(app, sum_r, HitAction::GitCommitField(0), CursorKind::Text, None);

            let desc_r = Rect::new(mr.x + 20.0, mr.y + 110.0, mr.w - 40.0, 68.0);
            gfx.fill_rounded_rect(desc_r, 8.0, inp_bg);
            gfx.stroke_rounded_rect(desc_r, 8.0, if *active_field == 1 { inp_focus } else { border_dim }, 1.0);
            desc_input.draw_wrapped(gfx, desc_r.inset(12.0, 8.0), FontKey::Ui12, pal);
            push_hit(app, desc_r, HitAction::GitCommitField(1), CursorKind::Text, None);

            let mut opt_y = mr.y + 188.0;
            if show_stage_toggle {
                let tg_r = Rect::new(mr.x + 20.0, opt_y, mr.w - 40.0, 22.0);
                let tg_hov = modal_hovered(app, tg_r);
                let cb_r = Rect::new(tg_r.x, tg_r.y + 4.0, 14.0, 14.0);
                draw_ui_checkbox(gfx, cb_r, *stage_all, tg_hov, pal);
                gfx.draw_text(
                    "Stage all modified & untracked changes",
                    Rect::new(tg_r.x + 22.0, tg_r.y, tg_r.w - 22.0, tg_r.h),
                    FontKey::Ui12,
                    if tg_hov { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                );
                push_hit(app, tg_r, HitAction::GitCommitToggleStageAll, CursorKind::Pointer, None);
                opt_y += 24.0;
            }

            let am_r = Rect::new(mr.x + 20.0, opt_y, mr.w - 40.0, 22.0);
            let am_hov = modal_hovered(app, am_r);
            draw_ui_checkbox(gfx, Rect::new(am_r.x, am_r.y + 4.0, 14.0, 14.0), *amend, am_hov, pal);
            gfx.draw_text(
                "Amend last commit",
                Rect::new(am_r.x + 22.0, am_r.y, am_r.w - 22.0, am_r.h),
                FontKey::Ui12,
                if am_hov { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            push_hit(app, am_r, HitAction::GitCommitToggleAmend, CursorKind::Pointer, None);

            let can_submit = !input.text.trim().is_empty() && (*amend || *staged_count > 0 || (*stage_all && *unstaged_count > 0));
            gfx.draw_text(
                "Ctrl+Enter to commit",
                Rect::new(mr.x + 20.0, mr.y + mh - 46.0, 160.0, 28.0),
                FontKey::Ui11,
                pal.text_dim,
                TextAlign::Left,
            );
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 70.0, mr.y + mh - 46.0, 70.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, mr.y + mh - 46.0, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, if *amend { "Amend" } else { "Commit" }, UiBtnVariant::Primary, can_submit, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::GitCommitSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::GitClone { url_input, dest_dir } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let mh = 172.0;
            let dest_lbl = dest_dir
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| format!("Clone into {s}"))
                .unwrap_or_else(|| format!("Clone into {}", dest_dir.to_string_lossy()));
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Clone Git Repository", Some(&dest_lbl), pal);
            let (_, _, inp_bg, _, inp_focus) = modal_card_colors(pal);
            let box_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mr.w - 40.0, 34.0);
            gfx.fill_rounded_rect(box_r, 8.0, inp_bg);
            gfx.stroke_rounded_rect(box_r, 8.0, inp_focus, 1.0);
            url_input.draw(gfx, box_r.inset(12.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, box_r, HitAction::ModalInputClick(0), CursorKind::Text, None);

            let can_submit = !url_input.text.trim().is_empty();
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 68.0, mr.y + mh - 46.0, 68.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, mr.y + mh - 46.0, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Clone", UiBtnVariant::Primary, can_submit, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::GitCloneSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::NetworkConnect { unc_input, drive_letters, drive_idx } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let mh = 208.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Connect Network Share", Some("Enter a UNC share path and optional drive letter"), pal);
            let (_, _, inp_bg, inp_border, inp_focus) = modal_card_colors(pal);
            let box_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mr.w - 40.0, 34.0);
            gfx.fill_rounded_rect(box_r, 8.0, inp_bg);
            gfx.stroke_rounded_rect(box_r, 8.0, inp_focus, 1.0);
            unc_input.draw(gfx, box_r.inset(12.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, box_r, HitAction::ModalInputClick(0), CursorKind::Text, None);

            gfx.draw_text("Drive letter", Rect::new(mr.x + 20.0, mr.y + 112.0, 86.0, 28.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            let drv_r = Rect::new(mr.x + 110.0, mr.y + 112.0, mr.w - 130.0, 28.0);
            let drv_hov = modal_hovered(app, drv_r);
            gfx.fill_rounded_rect(drv_r, 6.0, if drv_hov { pal.bg_hover } else { inp_bg });
            gfx.stroke_rounded_rect(drv_r, 6.0, inp_border, 1.0);
            let drv_lbl = drive_letters.get(*drive_idx).map(|s| s.as_str()).unwrap_or("None (UNC path only)");
            gfx.draw_text(drv_lbl, Rect::new(drv_r.x + 10.0, drv_r.y, drv_r.w - 28.0, drv_r.h), FontKey::Ui12, pal.text_primary, TextAlign::Left);
            gfx.draw_text(theme::icons::CHEVRON_DOWN, Rect::new(drv_r.x + drv_r.w - 22.0, drv_r.y, 16.0, drv_r.h), FontKey::Icon10, pal.text_muted, TextAlign::Center);
            push_hit(app, drv_r, HitAction::NetworkConnectDriveCycle, CursorKind::Pointer, Some("Click to cycle available drive letter"));

            let can_submit = !unc_input.text.trim().is_empty();
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 74.0, mr.y + mh - 46.0, 74.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, mr.y + mh - 46.0, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Connect", UiBtnVariant::Primary, can_submit, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::NetworkConnectSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::FtpConnect { url_input } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let mh = 172.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Connect FTP / FTPS", Some("Supports ftp://<host>:21 and ftps://<host>:990"), pal);
            let (_, _, inp_bg, _, inp_focus) = modal_card_colors(pal);
            let box_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mr.w - 40.0, 34.0);
            gfx.fill_rounded_rect(box_r, 8.0, inp_bg);
            gfx.stroke_rounded_rect(box_r, 8.0, inp_focus, 1.0);
            url_input.draw(gfx, box_r.inset(12.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, box_r, HitAction::ModalInputClick(0), CursorKind::Text, None);

            let can_submit = !url_input.text.trim().is_empty();
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 74.0, mr.y + mh - 46.0, 74.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, mr.y + mh - 46.0, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Connect", UiBtnVariant::Primary, can_submit, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::FtpConnectSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::FtpAuth { loc, user_input, pass_input, active_field, error, .. } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let mh = if error.is_some() { 238.0 } else { 216.0 };
            let sub = loc.display_url();
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "FTP Authentication", Some(&sub), pal);
            let (_, _, inp_bg, inp_border, inp_focus) = modal_card_colors(pal);

            let mut fy = mr.y + 68.0;
            if let Some(err) = error {
                gfx.draw_text(err, Rect::new(mr.x + 20.0, fy, mr.w - 40.0, 18.0), FontKey::Ui115, theme::ACCENT_AMBER, TextAlign::Left);
                fy += 22.0;
            }

            gfx.draw_text("Username", Rect::new(mr.x + 20.0, fy, 74.0, 32.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            let ubox = Rect::new(mr.x + 98.0, fy, mr.w - 118.0, 32.0);
            gfx.fill_rounded_rect(ubox, 8.0, inp_bg);
            gfx.stroke_rounded_rect(ubox, 8.0, if *active_field == 0 { inp_focus } else { inp_border }, 1.0);
            user_input.draw(gfx, ubox.inset(10.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, ubox, HitAction::FtpAuthField(0), CursorKind::Text, None);
            fy += 40.0;

            gfx.draw_text("Password", Rect::new(mr.x + 20.0, fy, 74.0, 32.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            let pbox = Rect::new(mr.x + 98.0, fy, mr.w - 118.0, 32.0);
            gfx.fill_rounded_rect(pbox, 8.0, inp_bg);
            gfx.stroke_rounded_rect(pbox, 8.0, if *active_field == 1 { inp_focus } else { inp_border }, 1.0);
            pass_input.draw(gfx, pbox.inset(10.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, pbox, HitAction::FtpAuthField(1), CursorKind::Text, None);

            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 70.0, mr.y + mh - 46.0, 70.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, mr.y + mh - 46.0, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Sign in", UiBtnVariant::Primary, true, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::FtpAuthSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::GitCreateBranch { input, .. } => {
            let mw = 420.0f32.min(win.w - 32.0);
            let mh = 172.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Create Git Branch", Some("Creates and switches to the new local branch"), pal);
            let (_, _, inp_bg, _, inp_focus) = modal_card_colors(pal);
            let box_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mr.w - 40.0, 34.0);
            gfx.fill_rounded_rect(box_r, 8.0, inp_bg);
            gfx.stroke_rounded_rect(box_r, 8.0, inp_focus, 1.0);
            input.draw(gfx, box_r.inset(12.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, box_r, HitAction::ModalInputClick(0), CursorKind::Text, None);

            let can_submit = !input.text.trim().is_empty();
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 72.0, mr.y + mh - 46.0, 72.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, mr.y + mh - 46.0, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Create", UiBtnVariant::Primary, can_submit, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::GitCreateBranchSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::ExtractTo {
            archive_sub,
            browse_dir,
            entries,
            selected_idx,
            back_stack: _,
            dest_input,
            new_folder_input,
            scroll_y,
            target_scroll_y,
            max_scroll,
            loading,
            open_after,
            overwrite,
            ..
        } => {
            let mw = 640.0f32.min(win.w - 32.0);
            let mh = 436.0f32.min(win.h - 32.0);
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Extract Archive To", Some(archive_sub.as_str()), pal);
            let (_, border_dim, inp_bg, _, inp_focus) = modal_card_colors(pal);
            let panel_bg = if pal.is_dark { Color::rgb(0x1D, 0x1E, 0x22) } else { pal.bg_main };
            let bar_bg = if pal.is_dark { Color::rgb(0x20, 0x21, 0x25) } else { pal.bg_sidebar };

            let stack_cbs = mw < 436.0;
            let exp_bottom_reserve = if stack_cbs { 146.0 } else { 122.0 };
            let exp_r = Rect::new(mr.x + 20.0, mr.y + 62.0, mw - 40.0, (mh - exp_bottom_reserve).max(96.0));
            gfx.fill_rounded_rect(exp_r, 8.0, bar_bg);

            let top_h = 34.0;
            gfx.draw_line(exp_r.x, exp_r.y + top_h, exp_r.x + exp_r.w, exp_r.y + top_h, border_dim, 1.0);

            let new_btn_w = 72.0;
            let dest_r = Rect::new(exp_r.x + 7.0, exp_r.y + 5.0, (exp_r.w - new_btn_w - 20.0).max(120.0), 24.0);
            let dest_focused = dest_input.focused && new_folder_input.is_none();
            if dest_focused {
                gfx.fill_rounded_rect(dest_r, 4.5, inp_bg);
                gfx.stroke_rounded_rect(dest_r, 4.5, inp_focus.with_alpha(0.55), 1.0);
            }
            dest_input.draw(gfx, dest_r.inset(7.0, 0.0), FontKey::Ui12, pal);
            push_hit(app, dest_r, HitAction::ExtractModalFocusDest, CursorKind::Text, None);

            let new_r = Rect::new(exp_r.x + exp_r.w - new_btn_w - 7.0, exp_r.y + 5.0, new_btn_w, 24.0);
            let nf_hov = modal_hovered(app, new_r);
            let nf_press = modal_pressed(app, new_r);
            let nf_fill = if pal.is_dark {
                if nf_press { Color::rgb(0x3D, 0x40, 0x47) } else if nf_hov { Color::rgba(0x32, 0x34, 0x3A, 0.90) } else { Color::rgba(0x32, 0x34, 0x3A, 0.60) }
            } else if nf_press {
                pal.bg_pressed
            } else if nf_hov {
                pal.bg_hover
            } else {
                pal.bg_input
            };
            gfx.fill_rounded_rect(new_r, 5.0, nf_fill);
            gfx.stroke_rounded_rect(new_r, 5.0, border_dim, 1.0);
            gfx.draw_text(
                "New folder",
                new_r,
                FontKey::Ui11,
                if nf_hov || nf_press { pal.text_primary } else { pal.text_body },
                TextAlign::Center,
            );
            push_hit(app, new_r, HitAction::ExtractModalNewFolderStart, CursorKind::Pointer, None);

            let split_y = exp_r.y + top_h;
            let split_h = (exp_r.h - top_h).max(80.0);
            let rail_w = 152.0;
            let rail_r = Rect::new(exp_r.x, split_y, rail_w, split_h);
            gfx.draw_line(exp_r.x + rail_w, split_y, exp_r.x + rail_w, exp_r.y + exp_r.h, border_dim, 1.0);

            struct ModalPlaceItem {
                label: String,
                path: PathBuf,
                cache_key: String,
                fallback_icon: &'static str,
            }
            let mut sidebar_places: Vec<ModalPlaceItem> = Vec::with_capacity(8);
            if !app.places.desktop.as_os_str().is_empty() {
                sidebar_places.push(ModalPlaceItem {
                    label: "Desktop".into(),
                    path: app.places.desktop.clone(),
                    cache_key: "qa:desktop".into(),
                    fallback_icon: theme::icons::MONITOR,
                });
            }
            if !app.places.documents.as_os_str().is_empty() {
                sidebar_places.push(ModalPlaceItem {
                    label: "Documents".into(),
                    path: app.places.documents.clone(),
                    cache_key: "qa:documents".into(),
                    fallback_icon: theme::icons::DOCUMENT,
                });
            }
            if !app.places.downloads.as_os_str().is_empty() {
                sidebar_places.push(ModalPlaceItem {
                    label: "Downloads".into(),
                    path: app.places.downloads.clone(),
                    cache_key: "qa:downloads".into(),
                    fallback_icon: theme::icons::DOWNLOAD,
                });
            }
            if let Some(ref repos) = app.places.repos {
                sidebar_places.push(ModalPlaceItem {
                    label: "Projects".into(),
                    path: repos.clone(),
                    cache_key: "qa:repos".into(),
                    fallback_icon: theme::icons::FOLDER,
                });
            } else if !app.places.home.as_os_str().is_empty() {
                sidebar_places.push(ModalPlaceItem {
                    label: "Home".into(),
                    path: app.places.home.clone(),
                    cache_key: "nav:home".into(),
                    fallback_icon: theme::icons::HOME,
                });
            }
            for drv in app.places.drives.iter().take(4) {
                let lbl = if drv.label.is_empty() {
                    drv.path.to_string_lossy().trim_end_matches('\\').to_string()
                } else {
                    drv.label.clone()
                };
                sidebar_places.push(ModalPlaceItem {
                    label: lbl,
                    path: drv.path.clone(),
                    cache_key: format!("drive:{}", drv.id),
                    fallback_icon: theme::icons::DRIVE,
                });
            }

            gfx.push_clip(rail_r);
            let mut ry = rail_r.y + 6.0;
            for item in sidebar_places {
                if ry + 26.0 > rail_r.y + rail_r.h {
                    break;
                }
                let rr = Rect::new(rail_r.x + 6.0, ry, rail_r.w - 12.0, 26.0);
                let active = *browse_dir == item.path;
                let hov = modal_hovered(app, rr);
                if active {
                    gfx.fill_rounded_rect(rr, 5.5, pal.bg_selected);
                } else if hov {
                    gfx.fill_rounded_rect(rr, 5.5, pal.bg_hover);
                }
                let icon_r = Rect::new(rr.x + 7.0, rr.y + 5.0, 16.0, 16.0);
                let mut drew_bmp = false;
                if app.settings.icon_style == crate::theme::IconStyle::Windows {
                    let bmp = app
                        .icon_cache
                        .get(&item.cache_key)
                        .or_else(|| app.icon_cache.get("__folder_sm__"));
                    if let Some(b) = bmp {
                        draw_bitmap_fit(gfx, b, icon_r, 1.0);
                        drew_bmp = true;
                    }
                }
                if !drew_bmp {
                    gfx.draw_text(
                        item.fallback_icon,
                        icon_r,
                        FontKey::Icon12,
                        if active { pal.text_primary } else { pal.text_secondary },
                        TextAlign::Center,
                    );
                }
                gfx.draw_text(
                    &item.label,
                    Rect::new(rr.x + 29.0, rr.y, rr.w - 33.0, rr.h),
                    FontKey::Ui115,
                    if active || hov { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                );
                push_hit(app, rr, HitAction::ExtractModalNavigate(item.path), CursorKind::Pointer, None);
                ry += 28.0;
            }
            gfx.pop_clip();

            let right_x = exp_r.x + rail_w + 1.0;
            let right_w = (exp_r.w - rail_w - 1.0).max(160.0);
            let right_area = Rect::new(right_x, split_y + 1.0, right_w, (split_h - 1.0).max(40.0));
            gfx.fill_rounded_rect(right_area, 8.0, panel_bg);
            gfx.fill_rect(Rect::new(right_area.x, right_area.y, 10.0, 10.0), panel_bg);
            gfx.fill_rect(Rect::new(right_area.x + right_area.w - 10.0, right_area.y, 10.0, 10.0), panel_bg);
            gfx.fill_rect(Rect::new(right_area.x, right_area.y + right_area.h - 10.0, 10.0, 10.0), panel_bg);

            let list_r = right_area;
            let row_h = 26.0;
            let row_step = 28.0;
            let inline_h = if new_folder_input.is_some() { 30.0 } else { 0.0 };
            let content_h = 6.0 + inline_h + (entries.len() as f32) * row_step;
            let sc_max = (content_h - list_r.h).max(0.0);
            *max_scroll = sc_max;
            *scroll_y = (*scroll_y).clamp(0.0, sc_max);
            *target_scroll_y = (*target_scroll_y).clamp(0.0, sc_max);
            let sy_off = *scroll_y;

            gfx.push_clip(list_r);
            let mut cy = list_r.y + 5.0 - sy_off;
            if let Some(ref mut nf_inp) = *new_folder_input {
                let nf_r = Rect::new(list_r.x + 6.0, cy, list_r.w - 14.0, row_h);
                gfx.fill_rounded_rect(nf_r, 5.5, inp_bg);
                gfx.stroke_rounded_rect(nf_r, 5.5, inp_focus, 1.0);
                let icon_r = Rect::new(nf_r.x + 7.0, nf_r.y + 5.0, 16.0, 16.0);
                if app.settings.icon_style == crate::theme::IconStyle::Windows {
                    if let Some(b) = app.icon_cache.get("__folder_sm__") {
                        draw_bitmap_fit(gfx, b, icon_r, 1.0);
                    } else {
                        gfx.draw_text(theme::icons::FOLDER, icon_r, FontKey::Icon12, pal.text_primary, TextAlign::Center);
                    }
                } else {
                    gfx.draw_text(theme::icons::FOLDER, icon_r, FontKey::Icon12, pal.text_primary, TextAlign::Center);
                }
                let ok_nf = Rect::new(nf_r.x + nf_r.w - 46.0, nf_r.y + 2.0, 22.0, 22.0);
                let cancel_nf = Rect::new(nf_r.x + nf_r.w - 23.0, nf_r.y + 2.0, 22.0, 22.0);
                nf_inp.draw(gfx, Rect::new(nf_r.x + 28.0, nf_r.y, nf_r.w - 76.0, nf_r.h), FontKey::Ui12, pal);
                gfx.draw_text(theme::icons::CHECK, ok_nf, FontKey::Icon10, pal.text_primary, TextAlign::Center);
                gfx.draw_text(theme::icons::CLOSE, cancel_nf, FontKey::Icon10, pal.text_secondary, TextAlign::Center);
                push_hit(app, ok_nf, HitAction::ExtractModalNewFolderCreate, CursorKind::Pointer, Some("Create folder"));
                push_hit(app, cancel_nf, HitAction::ExtractModalNewFolderCancel, CursorKind::Pointer, Some("Cancel"));
                cy += inline_h;
            }

            if entries.is_empty() && new_folder_input.is_none() {
                let empty_lbl = if *loading { "Loading..." } else { "Empty folder" };
                gfx.draw_text(empty_lbl, list_r, FontKey::Ui12, pal.text_dim, TextAlign::Center);
            } else if !entries.is_empty() {
                let first_vis = (((list_r.y - cy).max(0.0)) / row_step).floor() as usize;
                let max_vis = ((list_r.h / row_step).ceil() as usize) + 2;
                let end_vis = (first_vis + max_vis).min(entries.len());
                let typed_dest = dest_input.text.trim();
                for idx in first_vis..end_vis {
                    let ry_row = cy + (idx as f32) * row_step;
                    let rr = Rect::new(list_r.x + 6.0, ry_row, list_r.w - 14.0, row_h);
                    let entry = &entries[idx];
                    let path_match = entry.is_dir && typed_dest.eq_ignore_ascii_case(&entry.path.to_string_lossy());
                    let is_sel = *selected_idx == Some(idx) || path_match;
                    let hov = modal_hovered(app, rr);
                    if is_sel {
                        gfx.fill_rounded_rect(rr, 5.5, pal.bg_selected);
                    } else if hov {
                        gfx.fill_rounded_rect(rr, 5.5, pal.bg_hover);
                    }
                    app.queue_entry_icon(entry, 48);
                    let icon_r = Rect::new(rr.x + 7.0, rr.y + 5.0, 16.0, 16.0);
                    draw_entry_icon(app, gfx, entry, icon_r, 16.0, pal);
                    let size_w = if entry.is_dir { 0.0 } else { 62.0 };
                    let name_col = if entry.is_dir {
                        if is_sel || hov { pal.text_primary } else { pal.text_body }
                    } else {
                        pal.text_secondary
                    };
                    gfx.draw_text(
                        &entry.name,
                        Rect::new(rr.x + 29.0, rr.y, (rr.w - 36.0 - size_w).max(60.0), rr.h),
                        FontKey::Ui12,
                        name_col,
                        TextAlign::Left,
                    );
                    if !entry.is_dir {
                        gfx.draw_text(
                            &entry.size_label,
                            Rect::new(rr.x + rr.w - size_w - 6.0, rr.y, size_w, rr.h),
                            FontKey::Ui11,
                            pal.text_dim,
                            TextAlign::Right,
                        );
                    }
                    let hy0 = rr.y.max(list_r.y);
                    let hy1 = (rr.y + rr.h).min(list_r.y + list_r.h);
                    if hy1 > hy0 {
                        push_hit(
                            app,
                            Rect::new(rr.x, hy0, rr.w, hy1 - hy0),
                            HitAction::ExtractModalSelectEntry(idx),
                            if entry.is_dir { CursorKind::Pointer } else { CursorKind::Arrow },
                            None,
                        );
                    }
                }
            }
            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, list_r, content_h, sy_off, Some(ScrollTarget::ExtractModal), pal);
            gfx.stroke_rounded_rect(exp_r, 8.0, border_dim, 1.0);

            let stack_cbs = mw < 436.0;
            let footer_y = mr.y + mh - 46.0;
            let cb_y = if stack_cbs { footer_y - 26.0 } else { footer_y + 3.0 };
            let cb_w_max = ((mr.w - 48.0) * 0.5).max(90.0);
            let cb1_w = if stack_cbs { cb_w_max.min(118.0) } else { 114.0 };
            let cb1_r = Rect::new(mr.x + 20.0, cb_y, cb1_w, 22.0);
            let cb1_hov = modal_hovered(app, cb1_r);
            draw_ui_checkbox(gfx, Rect::new(cb1_r.x, cb1_r.y + 4.0, 14.0, 14.0), *open_after, cb1_hov, pal);
            gfx.draw_text(
                "Open when done",
                Rect::new(cb1_r.x + 21.0, cb1_r.y, cb1_r.w - 21.0, cb1_r.h),
                FontKey::Ui115,
                if cb1_hov { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            push_hit(app, cb1_r, HitAction::ExtractModalToggleOpenAfter, CursorKind::Pointer, None);

            let cb2_w = if stack_cbs { cb_w_max.min(112.0) } else { 108.0 };
            let cb2_r = Rect::new(cb1_r.x + cb1_r.w + 10.0, cb_y, cb2_w, 22.0);
            let cb2_hov = modal_hovered(app, cb2_r);
            draw_ui_checkbox(gfx, Rect::new(cb2_r.x, cb2_r.y + 4.0, 14.0, 14.0), *overwrite, cb2_hov, pal);
            gfx.draw_text(
                "Overwrite files",
                Rect::new(cb2_r.x + 21.0, cb2_r.y, cb2_r.w - 21.0, cb2_r.h),
                FontKey::Ui115,
                if cb2_hov { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            push_hit(app, cb2_r, HitAction::ExtractModalToggleOverwrite, CursorKind::Pointer, None);

            let can_submit = !dest_input.text.trim().is_empty();
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - 72.0, footer_y, 72.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 64.0, footer_y, 64.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Extract", UiBtnVariant::Primary, can_submit, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(
                app,
                ok_r,
                if can_submit { HitAction::ExtractModalSubmit } else { HitAction::Noop },
                if can_submit { CursorKind::Pointer } else { CursorKind::Arrow },
                None,
            );
        }
        ActiveModal::Settings {
            category,
            search_input,
            custom_hex_input,
            focus_search,
            hex_error,
            kbd_focus,
            scroll_y,
            target_scroll_y,
            max_scroll,
            recording_hotkey,
            recording_shortcut,
            bang_trigger_input,
            bang_name_input,
            bang_url_input,
            bang_focus,
            open_progress,
            closing,
            seg_anim_x,
            seg_target_x,
            body_view_h,
            color_picker_open,
            picker_hsv,
            picker_drag: _,
            picker_sv_rect,
            picker_hue_rect,
        } => {
            use crate::app::state::{SettingsCategory, SettingsKbdTarget};
            use crate::theme::{DateFormat, IconSizePreset, IconStyle, RowDensity, ThemeMode};

            app.settings_kbd_hits.clear();
            let hits_base = app.hits.len();
            let focus_ring_col = pal.text_primary;
            let kbd_idx = *kbd_focus;
            let mut color_trig_rect = Rect::default();

            let mw = (win.w - 48.0).clamp(360.0, 960.0).min((win.w - 20.0).max(280.0));
            let mh = (win.h - 48.0).clamp(280.0, 660.0).min((win.h - 20.0).max(220.0));
            let mr = Rect::new(
                ((win.w - mw) * 0.5).round(),
                ((win.h - mh) * 0.5).round(),
                mw,
                mh,
            );

            let p = (*open_progress).clamp(0.0, 1.0);
            let anims_on = app.animations_enabled();
            let eased = if !anims_on {
                1.0
            } else if *closing {
                p
            } else {
                1.0 - (1.0 - p).powi(3)
            };
            let anim_scale = if !anims_on {
                1.0
            } else if *closing {
                0.99 + 0.01 * eased
            } else {
                0.98 + 0.02 * eased
            };
            let anim_guard = gfx.push_opacity_scale(mr.x + mr.w * 0.5, mr.y + mr.h * 0.5, anim_scale, eased);

            let card_bg = pal.bg_main;
            let card_border = pal.border_menu;
            let inp_bg = pal.bg_input;
            let inp_focus = pal.border_focus;
            let side_bg = pal.bg_status_bar;
            let row_card_bg = pal.bg_grid_card;

            gfx.fill_rounded_rect(mr, 8.0, card_bg);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);

            let side_w = if mw < 560.0 {
                (mw * 0.28).clamp(124.0, 154.0)
            } else if mw < 720.0 {
                (mw * 0.25).clamp(158.0, 184.0)
            } else {
                (mw * 0.22).clamp(184.0, 214.0)
            };
            let side_r = Rect::new(mr.x, mr.y, side_w, mh);
            gfx.push_clip(side_r);
            gfx.fill_rounded_rect(mr, 8.0, side_bg);
            gfx.pop_clip();
            gfx.draw_line(mr.x + side_w, mr.y + 1.0, mr.x + side_w, mr.y + mh - 1.0, pal.border_subtle, 1.0);

            let reg_chrome_kbd = |app: &mut VelumApp, r: Rect, rad: f32, act: HitAction, is_text_input: bool| {
                let idx = app.settings_kbd_hits.len();
                app.settings_kbd_hits.push(SettingsKbdTarget {
                    action: act,
                    left_action: None,
                    right_action: None,
                    scroll_range: None,
                    is_text_input,
                });
                if kbd_idx == Some(idx) {
                    gfx.stroke_rounded_rect(r, rad, focus_ring_col, 2.0);
                }
            };

            let search_r = Rect::new(mr.x + 10.0, mr.y + 13.0, side_w - 20.0, 30.0);
            let s_hov = modal_hovered(app, search_r);
            gfx.fill_rounded_rect(search_r, 6.0, if *focus_search && search_input.focused { pal.bg_input_focus } else { inp_bg });
            gfx.stroke_rounded_rect(
                search_r,
                6.0,
                if *focus_search && search_input.focused {
                    inp_focus
                } else if s_hov {
                    pal.border_focus
                } else {
                    pal.border_subtle
                },
                1.0,
            );
            let has_sq = !search_input.text.is_empty();
            let s_inp_r = Rect::new(
                search_r.x + 10.0,
                search_r.y,
                (search_r.w - if has_sq { 38.0 } else { 18.0 }).max(40.0),
                search_r.h,
            );
            search_input.draw(gfx, s_inp_r, FontKey::Ui12, pal);
            push_hit(app, search_r, HitAction::SettingsFocusSearch, CursorKind::Text, None);
            reg_chrome_kbd(app, search_r, 6.0, HitAction::SettingsFocusSearch, true);
            if has_sq {
                let clr_r = Rect::new(search_r.x + search_r.w - 27.0, search_r.y + 3.0, 24.0, 24.0);
                let clr_hov = modal_hovered(app, clr_r);
                if clr_hov {
                    gfx.fill_rounded_rect(clr_r, 4.0, pal.bg_hover);
                }
                gfx.draw_text(
                    theme::icons::CLOSE,
                    clr_r,
                    FontKey::Icon10,
                    if clr_hov { pal.text_primary } else { pal.text_muted },
                    TextAlign::Center,
                );
                push_hit(app, clr_r, HitAction::SettingsClearSearch, CursorKind::Pointer, Some("Clear search"));
                reg_chrome_kbd(app, clr_r, 4.0, HitAction::SettingsClearSearch, false);
            }

            let nav_groups: &[(&str, &[SettingsCategory])] = &[
                ("Interface", &[SettingsCategory::Appearance]),
                (
                    "Workspace",
                    &[
                        SettingsCategory::FilesBrowsing,
                        SettingsCategory::LayoutNavigation,
                    ],
                ),
                ("System", &[SettingsCategory::SpotlightSystem]),
                ("Reference", &[SettingsCategory::ShortcutsAbout]),
            ];
            let nav_clip = Rect::new(mr.x, mr.y + 52.0, side_w - 2.0, (mh - 98.0).max(20.0));
            gfx.push_clip(nav_clip);
            let compact_nav = mh < 380.0;
            let grp_hdr_h = if compact_nav { 15.0 } else { 20.0 };
            let nav_row_h = if compact_nav { 23.0 } else { 29.0 };
            let nav_row_step = if compact_nav { 24.0 } else { 31.0 };
            let grp_gap = if compact_nav { 4.0 } else { 10.0 };
            let mut ny = mr.y + 56.0;
            let query = search_input.text.trim().to_ascii_lowercase();
            let searching = !query.is_empty();
            for (grp_lbl, items) in nav_groups {
                if ny + 14.0 <= nav_clip.y + nav_clip.h {
                    gfx.draw_text(
                        grp_lbl,
                        Rect::new(mr.x + 16.0, ny, side_w - 32.0, 16.0),
                        FontKey::Ui11,
                        pal.text_muted,
                        TextAlign::Left,
                    );
                }
                ny += grp_hdr_h;
                for &cat in *items {
                    let row_r = Rect::new(mr.x + 10.0, ny, side_w - 20.0, nav_row_h);
                    let active = !searching && *category == cat;
                    let hov = modal_hovered(app, row_r);
                    let press = modal_pressed(app, row_r);
                    if active {
                        gfx.fill_rounded_rect(row_r, 6.0, pal.bg_selected);
                        if !pal.is_dark {
                            gfx.stroke_rounded_rect(row_r, 6.0, pal.border_selected, 1.0);
                        }
                    } else if press {
                        gfx.fill_rounded_rect(row_r, 6.0, pal.bg_pressed);
                    } else if hov {
                        gfx.fill_rounded_rect(row_r, 6.0, pal.bg_hover);
                    }
                    gfx.draw_text(
                        cat.label(),
                        Rect::new(row_r.x + 10.0, row_r.y, row_r.w - 18.0, row_r.h),
                        FontKey::Ui12,
                        if active || hov { pal.text_primary } else { pal.text_body },
                        TextAlign::Left,
                    );
                    let cy0 = row_r.y.max(nav_clip.y);
                    let cy1 = (row_r.y + row_r.h).min(nav_clip.y + nav_clip.h);
                    if cy1 > cy0 {
                        push_hit(
                            app,
                            Rect::new(row_r.x, cy0, row_r.w, cy1 - cy0),
                            HitAction::SettingsSelectCategory(cat),
                            CursorKind::Pointer,
                            None,
                        );
                        reg_chrome_kbd(app, row_r, 6.0, HitAction::SettingsSelectCategory(cat), false);
                    }
                    ny += nav_row_step;
                }
                ny += grp_gap;
            }
            gfx.pop_clip();

            let reset_r = Rect::new(mr.x + 10.0, mr.y + mh - 40.0, side_w - 20.0, 29.0);
            let rs_hov = modal_hovered(app, reset_r);
            let rs_press = modal_pressed(app, reset_r);
            if let Some(bg) = interactive_bg(rs_hov, rs_press, false, false, pal) {
                gfx.fill_rounded_rect(reset_r, 6.0, bg);
            }
            gfx.draw_text(
                "Reset to Defaults",
                Rect::new(reset_r.x + 10.0, reset_r.y, reset_r.w - 18.0, reset_r.h),
                FontKey::Ui12,
                if rs_hov { pal.text_primary } else { pal.text_secondary },
                TextAlign::Left,
            );
            push_hit(app, reset_r, HitAction::SettingsResetDefaults, CursorKind::Pointer, None);
            reg_chrome_kbd(app, reset_r, 6.0, HitAction::SettingsResetDefaults, false);

            let content_x = mr.x + side_w;
            let content_w = mw - side_w;
            let close_r = Rect::new(mr.x + mr.w - 36.0, mr.y + 12.0, 24.0, 24.0);
            let cl_hov = modal_hovered(app, close_r);
            let cl_press = modal_pressed(app, close_r);
            if let Some(bg) = interactive_bg(cl_hov, cl_press, false, false, pal) {
                gfx.fill_rounded_rect(close_r, 6.0, bg);
            }
            gfx.draw_text(
                theme::icons::CLOSE,
                close_r,
                FontKey::Icon10,
                if cl_hov || cl_press { pal.text_primary } else { pal.text_muted },
                TextAlign::Center,
            );
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, Some("Close"));
            reg_chrome_kbd(app, close_r, 6.0, HitAction::ModalClose, false);

            let body_r = Rect::new(content_x + 1.0, mr.y + 38.0, content_w - 2.0, (mh - 48.0).max(80.0));
            *body_view_h = body_r.h;
            let sy_off = *scroll_y;
            let h_pad = if body_r.w < 380.0 { 14.0 } else if body_r.w < 540.0 { 18.0 } else { 24.0 };
            let px = body_r.x + h_pad;
            let pw = (body_r.w - h_pad * 2.0).max(200.0);
            let content_top_y = body_r.y + 4.0 - sy_off;
            let mut cy = content_top_y;

            let contains_ci = |hay: &str, needle_low: &str| -> bool {
                let nb = needle_low.as_bytes();
                if nb.is_empty() {
                    return true;
                }
                hay.as_bytes().windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
            };
            let matches_q = |title: &str, desc: &str, kw: &str| -> bool {
                if !searching {
                    return true;
                }
                contains_ci(title, &query)
                    || contains_ci(desc, &query)
                    || contains_ci(kw, &query)
            };

            let draw_section_hdr = |gfx: &Renderer, title: &str, y: &mut f32| {
                gfx.draw_text(
                    title,
                    Rect::new(px + 2.0, *y, pw, 16.0),
                    FontKey::Ui12,
                    pal.text_secondary,
                    TextAlign::Left,
                );
                *y += 22.0;
            };

            let row_h = 50.0_f32;
            let push_clipped = |app: &mut VelumApp, r: Rect, act: HitAction, cur: CursorKind, tip: Option<&'static str>| {
                let y0 = r.y.max(body_r.y);
                let y1 = (r.y + r.h).min(body_r.y + body_r.h);
                if y1 > y0 {
                    push_hit(app, Rect::new(r.x, y0, r.w, y1 - y0), act, cur, tip);
                }
            };
            let reg_body_kbd = |app: &mut VelumApp,
                                r: Rect,
                                rad: f32,
                                act: HitAction,
                                left_action: Option<HitAction>,
                                right_action: Option<HitAction>,
                                is_text_input: bool| {
                let idx = app.settings_kbd_hits.len();
                app.settings_kbd_hits.push(SettingsKbdTarget {
                    action: act,
                    left_action,
                    right_action,
                    scroll_range: Some((r.y - content_top_y, r.y + r.h - content_top_y)),
                    is_text_input,
                });
                if kbd_idx == Some(idx) {
                    gfx.stroke_rounded_rect(r, rad, focus_ring_col, 2.0);
                }
            };

            enum RowControl<'a> {
                Switch(bool, HitAction),
                Cycle(&'a str, HitAction),
                Button(&'a str, HitAction),
                Hotkey,
                Shortcut(&'a str),
                TextValue(&'a str),
                Segmented(usize, Vec<(&'a str, bool, HitAction)>),
            }

            let draw_card_rows = |app: &mut VelumApp,
                                  y: &mut f32,
                                  seg_anim_x: &mut [Option<f32>; 8],
                                  seg_target_x: &mut [f32; 8],
                                  rows: Vec<(&str, &str, RowControl<'_>)>| {
                if rows.is_empty() {
                    return;
                }
                let is_stacked = |ctrl: &RowControl<'_>| {
                    pw < 340.0 && matches!(ctrl, RowControl::Button(..) | RowControl::Segmented(..))
                };
                let card_h: f32 = rows
                    .iter()
                    .map(|(_, _, c)| if is_stacked(c) { 78.0 } else { row_h })
                    .sum();
                let card_r = Rect::new(px, *y, pw, card_h);
                gfx.fill_rounded_rect(card_r, 8.0, row_card_bg);
                gfx.stroke_rounded_rect(card_r, 8.0, pal.border_subtle, 1.0);
                let mut ry = *y;
                for (i, (title, desc, ctrl)) in rows.into_iter().enumerate() {
                    let stacked = is_stacked(&ctrl);
                    let rh = if stacked { 78.0 } else { row_h };
                    let rr = Rect::new(px, ry, pw, rh);
                    if i > 0 {
                        gfx.draw_line(px + 1.0, ry, px + pw - 1.0, ry, pal.border_subtle, 1.0);
                    }
                    let clickable_row = matches!(ctrl, RowControl::Switch(..) | RowControl::Cycle(..));
                    let hov = modal_hovered(app, rr);
                    let press = modal_pressed(app, rr);
                    if clickable_row && (hov || press) {
                        let bg = if press { pal.bg_pressed } else { pal.bg_hover };
                        gfx.fill_rounded_rect(rr.inset(2.0, 2.0), 6.0, bg);
                    }
                    let row_visible = ry + rh >= body_r.y && ry <= body_r.y + body_r.h;
                    let ctrl_reserve = if stacked {
                        0.0
                    } else {
                        match &ctrl {
                            RowControl::Segmented(_, opts) => (opts.len() as f32 * 80.0).min((pw * 0.52).max(120.0)),
                            RowControl::Cycle(..) => 172.0_f32.min((pw * 0.44).max(100.0)),
                            RowControl::Hotkey => 140.0_f32.min((pw * 0.44).max(96.0)),
                            RowControl::Shortcut(_) | RowControl::TextValue(_) => 150.0_f32.min((pw * 0.42).max(90.0)),
                            RowControl::Button(..) => 96.0_f32.min((pw * 0.36).max(68.0)),
                            RowControl::Switch(..) => 44.0,
                        }
                    };
                    let text_w = (pw - 30.0 - ctrl_reserve - if stacked { 0.0 } else { 10.0 }).max(24.0);
                    if row_visible {
                        gfx.draw_text(
                            title,
                            Rect::new(px + 14.0, ry + 7.0, text_w, 18.0),
                            FontKey::Ui125,
                            pal.text_primary,
                            TextAlign::Left,
                        );
                        gfx.draw_text(
                            desc,
                            Rect::new(px + 14.0, ry + 26.0, text_w, 16.0),
                            FontKey::Ui115,
                            pal.text_muted,
                            TextAlign::Left,
                        );
                    }

                    match ctrl {
                        RowControl::Switch(on, act) => {
                            let cb_r = Rect::new(px + pw - 16.0 - 15.0, ry + (rh - 15.0) * 0.5, 15.0, 15.0);
                            draw_ui_checkbox(gfx, cb_r, on, hov || press, pal);
                            push_clipped(app, rr, act.clone(), CursorKind::Pointer, None);
                            reg_body_kbd(app, rr.inset(1.0, 1.0), 6.0, act, None, None, false);
                        }
                        RowControl::Cycle(val, act) => {
                            let pill_w = (gfx.measure_text(val, FontKey::Ui12) + 34.0).clamp(108.0, 176.0_f32.min(pw * 0.44));
                            let pill_r = Rect::new(px + pw - 14.0 - pill_w, ry + (rh - 26.0) * 0.5, pill_w, 26.0);
                            gfx.fill_rounded_rect(pill_r, 6.0, inp_bg);
                            gfx.stroke_rounded_rect(
                                pill_r,
                                6.0,
                                if hov { pal.border_focus } else { pal.border_subtle },
                                1.0,
                            );
                            gfx.draw_text(
                                val,
                                Rect::new(pill_r.x + 10.0, pill_r.y, pill_r.w - 30.0, pill_r.h),
                                FontKey::Ui12,
                                pal.text_primary,
                                TextAlign::Left,
                            );
                            gfx.draw_text(
                                theme::icons::CHEVRON_DOWN,
                                Rect::new(pill_r.x + pill_r.w - 22.0, pill_r.y, 14.0, pill_r.h),
                                FontKey::Icon10,
                                pal.text_muted,
                                TextAlign::Center,
                            );
                            push_clipped(app, rr, act.clone(), CursorKind::Pointer, None);
                            reg_body_kbd(app, rr.inset(1.0, 1.0), 6.0, act.clone(), Some(act.clone()), Some(act), false);
                        }
                        RowControl::Button(lbl, act) => {
                            let bw = (gfx.measure_text(lbl, FontKey::Ui12) + 24.0).max(72.0);
                            let br = if stacked {
                                Rect::new(px + 14.0, ry + 45.0, bw.min(pw - 28.0), 26.0)
                            } else {
                                Rect::new(px + pw - 14.0 - bw, ry + (rh - 26.0) * 0.5, bw, 26.0)
                            };
                            draw_ui_button(app, gfx, br, lbl, UiBtnVariant::Secondary, true, pal);
                            gfx.stroke_rounded_rect(br, 6.0, pal.border_subtle, 1.0);
                            push_clipped(app, br, act.clone(), CursorKind::Pointer, None);
                            reg_body_kbd(app, br, 6.0, act, None, None, false);
                        }
                        RowControl::Hotkey => {
                            let hk_pill = Rect::new(px + pw - 14.0 - 132.0, ry + (rh - 26.0) * 0.5, 132.0, 26.0);
                            let hk_y0 = hk_pill.y.max(body_r.y);
                            let hk_y1 = (hk_pill.y + hk_pill.h).min(body_r.y + body_r.h);
                            draw_hotkey_recorder_pill(
                                app,
                                gfx,
                                hk_pill,
                                &app.settings.spotlight_hotkey.clone(),
                                *recording_hotkey,
                                Some((hk_y0, hk_y1)),
                                pal,
                            );
                            reg_body_kbd(app, hk_pill, 6.0, HitAction::ToggleSpotlightHotkeyRecord, None, None, false);
                        }
                        RowControl::Shortcut(keys) => {
                            let kw = (gfx.measure_text(keys, FontKey::Mono11) + 16.0).max(48.0);
                            let kr = Rect::new(px + pw - 14.0 - kw, ry + (rh - 24.0) * 0.5, kw, 24.0);
                            gfx.fill_rounded_rect(kr, 5.0, inp_bg);
                            gfx.stroke_rounded_rect(kr, 5.0, pal.border_subtle, 1.0);
                            gfx.draw_text(keys, kr, FontKey::Mono11, pal.text_primary, TextAlign::Center);
                        }
                        RowControl::TextValue(val) => {
                            let val_w = 140.0_f32.min((pw * 0.40).max(76.0));
                            gfx.draw_text(
                                val,
                                Rect::new(px + pw - 14.0 - val_w, ry, val_w, rh),
                                FontKey::Ui12,
                                pal.text_secondary,
                                TextAlign::Right,
                            );
                        }
                        RowControl::Segmented(slot, opts) => {
                            let gap = 4.0_f32;
                            let seg_total = if stacked {
                                (opts.len() as f32 * 78.0).min((pw - 28.0).max(120.0))
                            } else {
                                (opts.len() as f32 * 78.0).min((pw * 0.52).max(120.0))
                            };
                            let seg_bg = if stacked {
                                Rect::new(px + 14.0, ry + 45.0, seg_total, 26.0)
                            } else {
                                Rect::new(px + pw - 14.0 - seg_total, ry + (rh - 26.0) * 0.5, seg_total, 26.0)
                            };
                            let n_opts = opts.len().max(1);
                            let sw = (seg_total - gap * (n_opts - 1) as f32) / n_opts as f32;
                            let active_pos = opts.iter().position(|(_, a, _)| *a).unwrap_or(0);
                            let next_act = opts[(active_pos + 1) % n_opts].2.clone();
                            let prev_act = opts[(active_pos + n_opts - 1) % n_opts].2.clone();
                            let tx = seg_bg.x + active_pos as f32 * (sw + gap);
                            let pill_x = if slot < 8 {
                                seg_target_x[slot] = tx;
                                if !app.animations_enabled() {
                                    seg_anim_x[slot] = Some(tx);
                                    tx
                                } else {
                                    *seg_anim_x[slot].get_or_insert(tx)
                                }
                            } else {
                                tx
                            };
                            for (si, &(_, active, _)) in opts.iter().enumerate() {
                                let sr = Rect::new(seg_bg.x + si as f32 * (sw + gap), seg_bg.y, sw, 26.0);
                                let s_hov = modal_hovered(app, sr);
                                let s_press = modal_pressed(app, sr);
                                if !active {
                                    if s_press {
                                        gfx.fill_rounded_rect(sr, 6.0, pal.bg_pressed);
                                    } else if s_hov {
                                        gfx.fill_rounded_rect(sr, 6.0, pal.bg_hover);
                                    }
                                }
                            }
                            let pill_r = Rect::new(pill_x, seg_bg.y, sw, 26.0);
                            gfx.fill_rounded_rect(pill_r, 6.0, pal.bg_selected);
                            gfx.stroke_rounded_rect(
                                pill_r,
                                6.0,
                                if pal.is_dark { pal.border_subtle } else { pal.border_selected },
                                1.0,
                            );
                            for (si, (olbl, active, act)) in opts.into_iter().enumerate() {
                                let sr = Rect::new(seg_bg.x + si as f32 * (sw + gap), seg_bg.y, sw, 26.0);
                                let s_hov = modal_hovered(app, sr);
                                let s_press = modal_pressed(app, sr);
                                gfx.draw_text(
                                    olbl,
                                    sr,
                                    FontKey::Ui115,
                                    if active || s_hov || s_press { pal.text_primary } else { pal.text_muted },
                                    TextAlign::Center,
                                );
                                push_clipped(app, sr, act, CursorKind::Pointer, None);
                            }
                            reg_body_kbd(app, seg_bg, 6.0, next_act.clone(), Some(prev_act), Some(next_act), false);
                        }
                    }
                    ry += rh;
                }
                *y += card_h + 14.0;
            };

            gfx.push_clip(body_r);

            let show_app = searching || *category == SettingsCategory::Appearance;
            let show_files = searching || *category == SettingsCategory::FilesBrowsing;
            let show_layout = searching || *category == SettingsCategory::LayoutNavigation;
            let show_sys = searching || *category == SettingsCategory::SpotlightSystem;
            let show_about = searching || *category == SettingsCategory::ShortcutsAbout;
            let mut rendered_any = false;

            if show_app {
                if matches_q("Theme mode", "Follow Windows dark/light setting or force Dark or Light Mica", "dark light system mica theme") {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Theme", &mut cy);
                    draw_card_rows(
                        app,
                        &mut cy,
                        seg_anim_x,
                        seg_target_x,
                        vec![(
                            "Theme mode",
                            "Match Windows appearance or pick Dark / Light Mica",
                            RowControl::Segmented(
                                0,
                                vec![
                                    ("System", app.settings.theme_mode == ThemeMode::System, HitAction::SettingsSetThemeMode(ThemeMode::System)),
                                    ("Dark", app.settings.theme_mode == ThemeMode::Dark, HitAction::SettingsSetThemeMode(ThemeMode::Dark)),
                                    ("Light", app.settings.theme_mode == ThemeMode::Light, HitAction::SettingsSetThemeMode(ThemeMode::Light)),
                                ],
                            ),
                        )],
                    );
                }

                if matches_q("Selection highlight", "Accent color for selected items, active tabs, and focus borders", "accent hex color highlight picker") {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Selection Highlight", &mut cy);
                    let stack_row = pw < 280.0;
                    let cur_swatch = app.settings.selection_accent.swatch_color(pal.is_dark);
                    let cur_hex = app.settings.selection_accent.to_hex();
                    let custom_trig_w = 108.0_f32;

                    let top_h = if stack_row { 82.0 } else { 52.0 };
                    let card_r = Rect::new(px, cy, pw, top_h);
                    gfx.fill_rounded_rect(card_r, 8.0, row_card_bg);
                    gfx.stroke_rounded_rect(card_r, 8.0, pal.border_subtle, 1.0);

                    let lbl_w = if stack_row {
                        (pw - 28.0).max(60.0)
                    } else {
                        (pw - 28.0 - custom_trig_w - 14.0).max(60.0)
                    };
                    gfx.draw_text(
                        "Accent color",
                        Rect::new(px + 14.0, cy + 8.0, lbl_w, 18.0),
                        FontKey::Ui125,
                        pal.text_primary,
                        TextAlign::Left,
                    );
                    gfx.draw_text(
                        "Highlight tint for selections and focus",
                        Rect::new(px + 14.0, cy + 27.0, lbl_w, 16.0),
                        FontKey::Ui115,
                        pal.text_muted,
                        TextAlign::Left,
                    );

                    let trig_r = if stack_row {
                        Rect::new(px + 14.0, cy + 48.0, custom_trig_w, 24.0)
                    } else {
                        Rect::new(px + pw - 14.0 - custom_trig_w, cy + 14.0, custom_trig_w, 24.0)
                    };
                    let trig_hov = modal_hovered(app, trig_r);
                    let trig_press = modal_pressed(app, trig_r);
                    if *color_picker_open {
                        gfx.fill_rounded_rect(trig_r, 6.0, pal.bg_selected);
                    } else if trig_press {
                        gfx.fill_rounded_rect(trig_r, 6.0, pal.bg_pressed);
                    } else if trig_hov {
                        gfx.fill_rounded_rect(trig_r, 6.0, pal.bg_hover);
                    } else {
                        gfx.fill_rounded_rect(trig_r, 6.0, inp_bg);
                    }
                    gfx.stroke_rounded_rect(
                        trig_r,
                        6.0,
                        if *color_picker_open || trig_hov { pal.border_focus } else { pal.border_subtle },
                        1.0,
                    );
                    let dot_r = Rect::new(trig_r.x + 6.0, trig_r.y + 6.0, 12.0, 12.0);
                    gfx.fill_rounded_rect(dot_r, 6.0, cur_swatch);
                    gfx.stroke_rounded_rect(dot_r, 6.0, pal.border_subtle, 1.0);
                    gfx.draw_text(
                        &cur_hex,
                        Rect::new(trig_r.x + 23.0, trig_r.y, trig_r.w - 40.0, trig_r.h),
                        FontKey::Mono11,
                        pal.text_primary,
                        TextAlign::Left,
                    );
                    gfx.draw_text(
                        theme::icons::CHEVRON_DOWN,
                        Rect::new(trig_r.x + trig_r.w - 19.0, trig_r.y, 13.0, trig_r.h),
                        FontKey::Icon10,
                        pal.text_muted,
                        TextAlign::Center,
                    );
                    push_clipped(app, trig_r, HitAction::SettingsToggleColorPicker, CursorKind::Pointer, Some("Custom color picker"));
                    reg_body_kbd(app, trig_r, 6.0, HitAction::SettingsToggleColorPicker, None, None, false);
                    color_trig_rect = trig_r;

                    cy += top_h + 14.0;
                }

                let mut icon_rows = Vec::new();
                if matches_q("Icon style", "Choose full Windows shell icons or clean minimal outlines", "icon style windows minimal") {
                    icon_rows.push((
                        "Icon style",
                        "Use rich Windows shell icons or minimal vector glyphs",
                        RowControl::Segmented(
                            1,
                            vec![
                                ("Windows 11", app.settings.icon_style == IconStyle::Windows, HitAction::SettingsSetIconStyle(IconStyle::Windows)),
                                ("Minimal", app.settings.icon_style == IconStyle::Minimal, HitAction::SettingsSetIconStyle(IconStyle::Minimal)),
                            ],
                        ),
                    ));
                }
                if matches_q("Icon size", "Adjust file and folder icon scale in list and grid views", "icon size compact large") {
                    icon_rows.push((
                        "Icon size",
                        "Scale file and folder icon dimensions across views",
                        RowControl::Segmented(
                            2,
                            vec![
                                ("Compact", app.settings.icon_size == IconSizePreset::Compact, HitAction::SettingsSetIconSize(IconSizePreset::Compact)),
                                ("Default", app.settings.icon_size == IconSizePreset::Default, HitAction::SettingsSetIconSize(IconSizePreset::Default)),
                                ("Large", app.settings.icon_size == IconSizePreset::Large, HitAction::SettingsSetIconSize(IconSizePreset::Large)),
                            ],
                        ),
                    ));
                }
                if matches_q("Row density", "Control vertical spacing between rows in list and details view", "row density spacing compact relaxed") {
                    icon_rows.push((
                        "Row density",
                        "Adjust vertical padding between rows in file lists",
                        RowControl::Segmented(
                            3,
                            vec![
                                ("Compact", app.settings.row_density == RowDensity::Compact, HitAction::SettingsSetRowDensity(RowDensity::Compact)),
                                ("Default", app.settings.row_density == RowDensity::Default, HitAction::SettingsSetRowDensity(RowDensity::Default)),
                                ("Relaxed", app.settings.row_density == RowDensity::Relaxed, HitAction::SettingsSetRowDensity(RowDensity::Relaxed)),
                            ],
                        ),
                    ));
                }
                if !icon_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Iconography & Density", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, icon_rows);
                }

                let mut motion_rows = Vec::new();
                if matches_q("Animations", "Subtle transitions for menus, panels, scrolling, and modals", "animations motion reduced fade slide") {
                    motion_rows.push(("Animations", "Subtle transitions for menus, panels, smooth scrolling, and modals", RowControl::Switch(app.settings.animations_enabled, HitAction::SettingsToggleAnimations)));
                }
                if matches_q("Spotlight animations", "Animate Spotlight preview panel, selection highlight, and height changes", "spotlight animations motion reduced") {
                    motion_rows.push(("Spotlight animations", "Animate Spotlight preview drawer, selection highlight, and transitions", RowControl::Switch(app.settings.spotlight_animations_enabled, HitAction::SettingsToggleSpotlightAnimations)));
                }
                if !motion_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Motion", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, motion_rows);
                }
            }

            if show_files {
                let mut vis_rows = Vec::new();
                if matches_q("Image & video thumbnails", "Render live thumbnails for images, videos, and PDFs", "thumbnails preview") {
                    vis_rows.push(("Image & video thumbnails", "Render live previews for images, videos, and PDFs", RowControl::Switch(app.settings.show_thumbnails, HitAction::SettingsToggleThumbnails)));
                }
                if matches_q("Show hidden items", "Display hidden files and folders in directory views", "hidden dotfiles") {
                    vis_rows.push(("Show hidden items", "Include hidden files and folders in directory views", RowControl::Switch(app.show_hidden, HitAction::SettingsToggleHidden)));
                }
                if matches_q("Show protected OS files", "Display system-protected files such as desktop.ini and Thumbs.db", "system protected os desktop.ini hidden") {
                    vis_rows.push(("Show protected OS files", "Include operating system files like desktop.ini in listings", RowControl::Switch(app.settings.show_system_files, HitAction::SettingsToggleSystemFiles)));
                }
                if matches_q("File name extensions", "Show file extensions such as .txt, .rs, or .zip", "extensions suffix") {
                    vis_rows.push(("File name extensions", "Always display file extensions alongside item names", RowControl::Switch(app.show_extensions, HitAction::MenuToggleExtensions)));
                }
                if matches_q("Date & time format", "Choose relative times or exact 24-hour / 12-hour timestamps", "date time relative exact 24h 12h format modified") {
                    vis_rows.push((
                        "Date & time format",
                        "Format timestamps in file lists and the preview pane",
                        RowControl::Segmented(
                            4,
                            vec![
                                ("Relative", app.settings.date_format == DateFormat::Relative, HitAction::SettingsSetDateFormat(DateFormat::Relative)),
                                ("24-hour", app.settings.date_format == DateFormat::Exact24, HitAction::SettingsSetDateFormat(DateFormat::Exact24)),
                                ("12-hour", app.settings.date_format == DateFormat::Exact12, HitAction::SettingsSetDateFormat(DateFormat::Exact12)),
                            ],
                        ),
                    ));
                }
                if matches_q("Show file sizes", "Display file size values in list, tiles, and content views", "file sizes bytes") {
                    vis_rows.push(("Show file sizes", "Display item size columns and metadata labels", RowControl::Switch(app.show_file_sizes, HitAction::SettingsToggleFileSizes)));
                }
                if matches_q("Compute folder sizes", "Calculate total size of subdirectories asynchronously", "folder sizes directory") {
                    vis_rows.push(("Compute folder sizes", "Calculate folder sizes in the background when browsing", RowControl::Switch(app.show_folder_sizes, HitAction::SettingsToggleFolderSizes)));
                }
                if matches_q("Color Tags column & sidebar", "Show file color tags column and tag filters in sidebar", "color tags labels") {
                    vis_rows.push(("Color Tags column & sidebar", "Enable color tag badges and sidebar tag filters", RowControl::Switch(app.show_tags, HitAction::SettingsToggleTags)));
                }
                if !vis_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Visibility & Format", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, vis_rows);
                }

                let mut sort_rows = Vec::new();
                if matches_q("Default sort field", "Default column used to order folders when navigating", "default sort name date size type") {
                    sort_rows.push(("Default sort field", "Initial sort column when opening folders", RowControl::Cycle(app.settings.default_sort_by.label(), HitAction::SettingsCycleDefaultSortBy)));
                }
                if matches_q("Default sort direction", "Sort items ascending or descending by default", "sort order ascending descending") {
                    sort_rows.push((
                        "Default sort direction",
                        "Order items ascending or descending in folders",
                        RowControl::Segmented(
                            5,
                            vec![
                                ("Ascending", app.settings.default_sort_asc, HitAction::SettingsSetDefaultSortAsc(true)),
                                ("Descending", !app.settings.default_sort_asc, HitAction::SettingsSetDefaultSortAsc(false)),
                            ],
                        ),
                    ));
                }
                if matches_q("Folders before files", "Keep folders grouped at the top regardless of sort order", "folders first directories sort") {
                    sort_rows.push(("Folders before files", "Always place directories above files when sorting", RowControl::Switch(app.settings.folders_first, HitAction::SettingsToggleFoldersFirst)));
                }
                if matches_q("Natural filename sorting", "Order numbers naturally so file2 comes before file10", "natural numerical sort order") {
                    sort_rows.push(("Natural filename sorting", "Sort numbered files naturally (file2 before file10)", RowControl::Switch(app.settings.natural_sort, HitAction::SettingsToggleNaturalSort)));
                }
                if !sort_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Sorting", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, sort_rows);
                }

                let mut beh_rows = Vec::new();
                if matches_q("Single-click to open items", "Open files and folders with a single click instead of double-click", "single click open") {
                    beh_rows.push(("Single-click to open items", "Open files and folders with one click (Ctrl/Shift still selects)", RowControl::Switch(app.settings.single_click_open, HitAction::SettingsToggleSingleClickOpen)));
                }
                if matches_q("Double-click blank area to go up", "Navigate to the parent folder by double-clicking empty space", "double click blank space parent up") {
                    beh_rows.push(("Double-click blank area to go up", "Go to parent directory when double-clicking empty space", RowControl::Switch(app.settings.double_click_up, HitAction::SettingsToggleDoubleClickUp)));
                }
                if matches_q("Confirm Recycle Bin delete", "Ask before moving files to the Windows Recycle Bin", "confirm trash recycle bin delete") {
                    beh_rows.push(("Confirm Recycle Bin delete", "Prompt for confirmation when pressing Delete", RowControl::Switch(app.settings.confirm_trash, HitAction::SettingsToggleConfirmTrash)));
                }
                if matches_q("Confirm permanent delete", "Show a confirmation dialog before permanently deleting items", "confirm delete shift permanent") {
                    beh_rows.push(("Confirm permanent delete", "Ask before permanently deleting items with Shift+Del or FTP", RowControl::Switch(app.settings.confirm_permanent_delete, HitAction::SettingsToggleConfirmPermDelete)));
                }
                if matches_q("Confirm changing file extension", "Warn before renaming a file to a different extension", "confirm extension rename warning") {
                    beh_rows.push(("Confirm changing file extension", "Warn before renaming a file's extension during inline rename", RowControl::Switch(app.settings.confirm_extension_change, HitAction::SettingsToggleConfirmExtChange)));
                }
                if !beh_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Interaction & Safety", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, beh_rows);
                }
            }

            if show_layout {
                let mut start_rows = Vec::new();
                if matches_q("Startup destination", "Choose which folder or view Velum opens on launch", "startup home last downloads desktop documents") {
                    start_rows.push(("Startup destination", "Folder or view opened when launching Velum", RowControl::Cycle(app.settings.startup_page.label(), HitAction::SettingsCycleStartupPage)));
                }
                if matches_q("Restore open tabs on startup", "Reopen tabs from your previous session when launching Velum", "restore tabs session startup") {
                    start_rows.push(("Restore open tabs on startup", "Reopen tabs from your last session automatically", RowControl::Switch(app.settings.restore_tabs_on_startup, HitAction::SettingsToggleRestoreTabs)));
                }
                if matches_q("Remember window size & position", "Restore Velum's window size, position, and maximized state", "window bounds size position maximized") {
                    start_rows.push(("Remember window size & position", "Restore window geometry and maximized state on launch", RowControl::Switch(app.settings.remember_window_bounds, HitAction::SettingsToggleRememberBounds)));
                }
                if matches_q("Confirm closing multiple tabs", "Ask before closing the window when multiple tabs are open", "confirm close tabs window exit") {
                    start_rows.push(("Confirm closing multiple tabs", "Prompt before exiting when 2 or more tabs are open", RowControl::Switch(app.settings.confirm_close_multiple_tabs, HitAction::SettingsToggleConfirmCloseTabs)));
                }
                if !start_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Startup & Window", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, start_rows);
                }

                let mut lay_rows = Vec::new();
                if matches_q("Default view layout", "Default layout mode for new tabs and windows", "default view list details grid tiles columns") {
                    lay_rows.push(("Default view layout", "Initial view style applied to new tabs and panes", RowControl::Cycle(app.settings.default_view_mode.label(), HitAction::SettingsCycleDefaultView)));
                }
                if matches_q("Open new tabs in dual pane", "Automatically split new tabs into a side-by-side dual pane", "dual pane split tabs") {
                    lay_rows.push(("Open new tabs in dual pane", "Start new tabs with dual-pane split view enabled", RowControl::Switch(app.settings.open_tabs_in_dual_pane, HitAction::SettingsToggleOpenTabsDualPane)));
                }
                if matches_q("Show status bar", "Display item count, selection size, terminal, and Git branch bar", "status bar footer bottom") {
                    lay_rows.push(("Show status bar", "Show the bottom status bar with selection summary and shortcuts", RowControl::Switch(app.settings.show_status_bar, HitAction::SettingsToggleStatusBar)));
                }
                if matches_q("Drive storage in sidebar", "Display free/used disk space bars under drives in the sidebar", "sidebar drive storage bar") {
                    lay_rows.push(("Drive storage in sidebar", "Show capacity bars beneath drives in the left sidebar", RowControl::Switch(app.settings.show_sidebar_drive_storage, HitAction::SettingsToggleSidebarDriveStorage)));
                }
                if matches_q("'Open in new pane' menu", "Include 'Open in new pane' inside folder context menus", "context menu open in new pane") {
                    lay_rows.push(("'Open in new pane' menu", "Show split-pane open option in folder context menus", RowControl::Switch(app.settings.ctx_open_in_new_pane, HitAction::SettingsToggleCtxOpenInNewPane)));
                }
                if !lay_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Layout & Interface Bars", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, lay_rows);
                }
            }

            if show_sys {
                let mut sp_rows = Vec::new();
                if matches_q("Global Spotlight Launcher", "Instant system-wide search, calculator, and command launcher", "spotlight launcher search") {
                    sp_rows.push(("Global Spotlight Launcher", "Background launcher for apps, files, math, and commands", RowControl::Switch(app.settings.spotlight_enabled, HitAction::SettingsToggleSpotlight)));
                }
                if matches_q("Start Spotlight on login", "Launch background Spotlight service automatically with Windows", "spotlight autostart login startup") {
                    sp_rows.push(("Start Spotlight on login", "Run Spotlight daemon automatically when Windows starts", RowControl::Switch(app.settings.spotlight_autostart, HitAction::SettingsToggleSpotlightAutostart)));
                }
                if matches_q("Spotlight shortcut", "Global keyboard shortcut used to summon Spotlight anywhere", "hotkey keybind shortcut alt+space") {
                    sp_rows.push(("Spotlight shortcut", "Click the keybind pill and press your desired shortcut", RowControl::Hotkey));
                }
                if !sp_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Global Spotlight", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, sp_rows);
                }

                if matches_q("Custom web bangs", "Add !bang web search shortcuts to Spotlight", "spotlight bang search shortcut url") {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Custom Web Bangs", &mut cy);
                    let list_cnt = app.settings.custom_bangs.len();
                    let form_h = 84.0_f32;
                    let card_h = form_h + list_cnt as f32 * 34.0;
                    let card_r = Rect::new(px, cy, pw, card_h);
                    gfx.fill_rounded_rect(card_r, 8.0, row_card_bg);
                    gfx.stroke_rounded_rect(card_r, 8.0, pal.border_subtle, 1.0);

                    let trig_w = 72.0_f32;
                    let name_w = (pw - 24.0 - trig_w - 8.0).max(60.0);
                    let add_w = 64.0_f32;
                    let url_w = (pw - 24.0 - add_w - 8.0).max(80.0);

                    let r_trig = Rect::new(px + 12.0, cy + 10.0, trig_w, 28.0);
                    let r_name = Rect::new(r_trig.x + trig_w + 8.0, cy + 10.0, name_w, 28.0);
                    let r_url = Rect::new(px + 12.0, cy + 46.0, url_w, 28.0);
                    let r_add = Rect::new(px + pw - 12.0 - add_w, cy + 46.0, add_w, 28.0);

                    for (fi, (bx_r, inp, fk)) in [
                        (r_trig, &mut *bang_trigger_input, FontKey::Mono115),
                        (r_name, &mut *bang_name_input, FontKey::Ui12),
                        (r_url, &mut *bang_url_input, FontKey::Mono11),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let foc = !*focus_search && !custom_hex_input.focused && *bang_focus == fi && inp.focused;
                        gfx.fill_rounded_rect(bx_r, 5.0, if foc { pal.bg_input_focus } else { inp_bg });
                        gfx.stroke_rounded_rect(bx_r, 5.0, if foc { pal.border_focus } else { pal.border_subtle }, 1.0);
                        inp.draw(gfx, bx_r.inset(8.0, 0.0), fk, pal);
                        push_clipped(app, bx_r, HitAction::SettingsBangField(fi), CursorKind::Text, None);
                    }
                    draw_ui_button(app, gfx, r_add, "Add", UiBtnVariant::Primary, true, pal);
                    push_clipped(app, r_add, HitAction::AddCustomBang, CursorKind::Pointer, Some("Add custom bang"));

                    let mut by_row = cy + form_h;
                    let bangs = app.settings.custom_bangs.clone();
                    for (bi, b) in bangs.iter().enumerate() {
                        gfx.draw_line(px + 1.0, by_row, px + pw - 1.0, by_row, pal.border_subtle, 1.0);
                        let row_lbl = format!("!{}  ·  {}  —  {}", b.trigger, b.name, b.url_template);
                        gfx.draw_text(&row_lbl, Rect::new(px + 14.0, by_row, (pw - 56.0).max(40.0), 34.0), FontKey::Mono11, pal.text_secondary, TextAlign::Left);
                        let del_r = Rect::new(px + pw - 34.0, by_row + 5.0, 24.0, 24.0);
                        let dhov = modal_hovered(app, del_r);
                        if dhov {
                            gfx.fill_rounded_rect(del_r, 5.0, pal.bg_hover);
                        }
                        gfx.draw_text(theme::icons::CLOSE, del_r, FontKey::Icon10, if dhov { theme::ACCENT_RED } else { pal.text_muted }, TextAlign::Center);
                        push_clipped(app, del_r, HitAction::RemoveCustomBang(bi), CursorKind::Pointer, Some("Remove custom bang"));
                        by_row += 34.0;
                    }
                    cy += card_h + 18.0;
                }

                let mut app_rows = Vec::new();
                if matches_q("Terminal application", "Choose which shell opens when launching Terminal here", "terminal powershell wt cmd shell console") {
                    app_rows.push(("Terminal application", "Preferred shell for 'Open Terminal here' and Ctrl+`", RowControl::Cycle(app.settings.terminal_app.label(), HitAction::SettingsCycleTerminalApp)));
                }
                if matches_q("Text & code editor", "Preferred editor for configuration files and 'Edit with' menu", "editor vscode notepad++ notepad code") {
                    app_rows.push(("Text & code editor", "Application used to edit files and settings.ini", RowControl::Cycle(app.settings.text_editor.label(), HitAction::SettingsCycleTextEditor)));
                }
                if !app_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Preferred Applications", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, app_rows);
                }

                let mut win_rows = Vec::new();
                if matches_q("Replace Win+E Explorer shortcut", "Open Velum instead of Windows Explorer when pressing Win+E", "win+e explorer replace default") {
                    win_rows.push(("Replace Win+E Explorer shortcut", "Launch Velum whenever you press Win+E", RowControl::Switch(app.settings.replace_win_e, HitAction::SettingsToggleReplaceWinE)));
                }
                if matches_q("Open settings.ini", "Edit raw Velum configuration file directly", "settings.ini config file") {
                    win_rows.push(("Configuration file", "Open Velum's settings.ini in your default editor", RowControl::Button("Open file", HitAction::SettingsOpenIni)));
                }
                if matches_q("Reset pinned folders", "Restore default Quick Access and Sidebar pins", "reset pins quick access sidebar") {
                    win_rows.push(("Reset Quick Access & Sidebar", "Restore all default pinned folders and sidebar groups", RowControl::Button("Reset pins", HitAction::SettingsResetPins)));
                }
                if !win_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Windows Integration & Data", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, win_rows);
                }
            }

            if show_about {
                let mut custom_sc_entries: Vec<(&'static str, String)> = Vec::new();
                for pe in crate::app::state::PALETTE_COMMANDS {
                    let cur_sc = app.resolved_shortcut_label(pe.action);
                    if !cur_sc.is_empty() || app.settings.custom_shortcuts.contains_key(pe.label) {
                        if matches_q(pe.label, "Customize keyboard shortcut", &cur_sc) {
                            custom_sc_entries.push((pe.label, cur_sc));
                        }
                    }
                }
                if !custom_sc_entries.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Keyboard Shortcuts", &mut cy);
                    let sc_rh = 40.0_f32;
                    let card_r = Rect::new(px, cy, pw, custom_sc_entries.len() as f32 * sc_rh);
                    gfx.fill_rounded_rect(card_r, 8.0, row_card_bg);
                    gfx.stroke_rounded_rect(card_r, 8.0, pal.border_subtle, 1.0);
                    let mut ry = cy;
                    for (idx, (lbl, keys)) in custom_sc_entries.iter().enumerate() {
                        if idx > 0 {
                            gfx.draw_line(px + 1.0, ry, px + pw - 1.0, ry, pal.border_subtle, 1.0);
                        }
                        let is_rec = recording_shortcut.as_deref() == Some(*lbl);
                        let is_custom = app.settings.custom_shortcuts.contains_key(*lbl);
                        let rst_w = if is_custom { 24.0 } else { 0.0 };
                        let pill_txt = if is_rec { "Press keys..." } else if keys.is_empty() { "Unbound" } else { keys.as_str() };
                        let pill_w = (gfx.measure_text(pill_txt, FontKey::Mono11) + 18.0).clamp(64.0, 148.0);
                        gfx.draw_text(
                            lbl,
                            Rect::new(px + 14.0, ry, (pw - 32.0 - pill_w - rst_w).max(40.0), sc_rh),
                            FontKey::Ui12,
                            pal.text_primary,
                            TextAlign::Left,
                        );
                        let kr = Rect::new(px + pw - 14.0 - rst_w - pill_w, ry + (sc_rh - 24.0) * 0.5, pill_w, 24.0);
                        let khov = modal_hovered(app, kr);
                        gfx.fill_rounded_rect(kr, 5.0, if is_rec { theme::ACCENT_CYAN.with_alpha(0.18) } else if khov { pal.bg_hover } else { inp_bg });
                        gfx.stroke_rounded_rect(kr, 5.0, if is_rec { theme::ACCENT_CYAN } else { pal.border_subtle }, 1.0);
                        gfx.draw_text(pill_txt, kr, FontKey::Mono11, if is_rec { theme::ACCENT_CYAN } else { pal.text_primary }, TextAlign::Center);
                        push_clipped(app, kr, HitAction::StartShortcutRecord((*lbl).to_string()), CursorKind::Pointer, Some("Click and press new shortcut"));
                        if is_custom {
                            let rr = Rect::new(kr.x + kr.w + 4.0, ry + (sc_rh - 22.0) * 0.5, 22.0, 22.0);
                            let rhov = modal_hovered(app, rr);
                            gfx.draw_text(theme::icons::REFRESH, rr, FontKey::Icon10, if rhov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
                            push_clipped(app, rr, HitAction::ClearShortcut((*lbl).to_string()), CursorKind::Pointer, Some("Reset shortcut to default"));
                        }
                        ry += sc_rh;
                    }
                    cy += custom_sc_entries.len() as f32 * sc_rh + 18.0;
                }

                if matches_q("Velum File Manager", "Native Rust + Direct2D file manager", "about version build onboarding welcome") {
                    rendered_any = true;
                    draw_section_hdr(gfx, "About", &mut cy);
                    draw_card_rows(
                        app,
                        &mut cy,
                        seg_anim_x,
                        seg_target_x,
                        vec![
                            (
                                "Velum File Manager",
                                "Native Rust + Direct2D Windows explorer & launcher",
                                RowControl::TextValue(concat!("v", env!("CARGO_PKG_VERSION"))),
                            ),
                            (
                                "Welcome guide",
                                "Replay the quick 3-step onboarding and integration setup",
                                RowControl::Button("Open", HitAction::OpenOnboarding),
                            ),
                        ],
                    );
                }

                let mut diag_rows = Vec::new();
                let crash_n = crate::crash::crash_report_count();
                if matches_q("Crash reports", "Local minidumps and panic logs", "crash logs minidump diagnostics folder") {
                    diag_rows.push((
                        "Crash reports",
                        if crash_n == 0 {
                            "No unhandled crashes recorded locally"
                        } else {
                            "Local minidumps and logs stored in AppData"
                        },
                        RowControl::Button("Open Folder", HitAction::SettingsOpenCrashFolder),
                    ));
                }
                if matches_q("Diagnostics bundle", "Export anonymized system info, settings, and logs", "diagnostics export bug report support") {
                    diag_rows.push((
                        "Diagnostics bundle",
                        "Export redacted settings, OS/GPU info, and crash logs",
                        RowControl::Button("Export", HitAction::SettingsExportDiagnostics),
                    ));
                }
                if crash_n > 0 && matches_q("Clear crash logs", "Remove stored crash minidumps and logs", "clear delete crash dumps") {
                    diag_rows.push((
                        "Clear crash logs",
                        "Delete stored minidumps and crash logs from disk",
                        RowControl::Button("Clear", HitAction::SettingsClearCrashLogs),
                    ));
                }
                if !diag_rows.is_empty() {
                    rendered_any = true;
                    draw_section_hdr(gfx, "Diagnostics", &mut cy);
                    draw_card_rows(app, &mut cy, seg_anim_x, seg_target_x, diag_rows);
                }
            }

            if searching && !rendered_any {
                gfx.draw_text(
                    "No matching settings",
                    Rect::new(px, body_r.y + 40.0, pw, 24.0),
                    FontKey::Ui13,
                    pal.text_muted,
                    TextAlign::Center,
                );
            }

            let content_h = (cy - content_top_y + 8.0).max(0.0);
            let sc_max = (content_h - body_r.h).max(0.0);
            *max_scroll = sc_max;
            *scroll_y = (*scroll_y).clamp(0.0, sc_max);
            *target_scroll_y = (*target_scroll_y).clamp(0.0, sc_max);

            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, body_r, content_h, *scroll_y, Some(ScrollTarget::SettingsModal), pal);
            gfx.stroke_rounded_rect(mr, 8.0, card_border, 1.0);
            gfx.pop_opacity_scale(anim_guard);
            if *color_picker_open
                && (color_trig_rect.w <= 0.0
                    || color_trig_rect.y + color_trig_rect.h <= body_r.y
                    || color_trig_rect.y >= body_r.y + body_r.h)
            {
                *color_picker_open = false;
            }
            if *closing {
                app.hits.truncate(hits_base);
            } else if *color_picker_open
                && color_trig_rect.w > 0.0
                && color_trig_rect.y + color_trig_rect.h > body_r.y
                && color_trig_rect.y < body_r.y + body_r.h
            {
                push_hit(app, win, HitAction::SettingsToggleColorPicker, CursorKind::Arrow, None);

                let dw = 248.0f32.min(win.w - 24.0);
                let dh = if hex_error.is_some() { 196.0 } else { 180.0 };
                let dx = (color_trig_rect.x + color_trig_rect.w - dw).clamp(12.0, (win.w - dw - 12.0).max(12.0));
                let below_y = color_trig_rect.y + color_trig_rect.h + 6.0;
                let dy = if below_y + dh <= win.h - 12.0 {
                    below_y
                } else {
                    (color_trig_rect.y - dh - 6.0).max(12.0)
                };
                let dr = Rect::new(dx.round(), dy.round(), dw, dh);
                let pop_bg = pal.bg_menu;
                gfx.fill_rounded_rect(dr, 8.0, pop_bg);
                push_hit(app, dr, HitAction::Noop, CursorKind::Arrow, None);

                let inner_x = dr.x + 12.0;
                let inner_w = dr.w - 24.0;
                let sv_r = Rect::new(inner_x, dr.y + 12.0, inner_w, 106.0);
                *picker_sv_rect = sv_r;

                let h_key = (picker_hsv.0 * 2.0).round() as u16;
                if app.color_picker_sv.as_ref().map(|(k, _)| *k) != Some(h_key) {
                    let bw: u32 = 160;
                    let bh: u32 = 96;
                    let mut buf = vec![0u8; (bw * bh * 4) as usize];
                    for py_i in 0..bh {
                        let v = 1.0 - (py_i as f32 / (bh - 1) as f32);
                        for px_i in 0..bw {
                            let s = px_i as f32 / (bw - 1) as f32;
                            let (rr, gg, bb) = crate::theme::hsv_to_rgb(picker_hsv.0, s, v);
                            let off = ((py_i * bw + px_i) * 4) as usize;
                            buf[off] = bb;
                            buf[off + 1] = gg;
                            buf[off + 2] = rr;
                            buf[off + 3] = 255;
                        }
                    }
                    if let Some(bmp) = gfx.create_bitmap_from_bgra(bw, bh, &buf) {
                        app.color_picker_sv = Some((h_key, bmp));
                    }
                }
                if let Some((_, ref sv_bmp)) = app.color_picker_sv {
                    gfx.draw_bitmap(sv_bmp, sv_r, 1.0);
                }
                gfx.mask_rounded_corners(sv_r, 4.0, pop_bg);
                gfx.stroke_rounded_rect(sv_r, 4.0, pal.border_subtle, 1.0);

                let cur_rgb = app.settings.selection_accent.rgb();
                let knob_x = sv_r.x + picker_hsv.1.clamp(0.0, 1.0) * sv_r.w;
                let knob_y = sv_r.y + (1.0 - picker_hsv.2.clamp(0.0, 1.0)) * sv_r.h;
                let ret_r = Rect::new(knob_x - 6.0, knob_y - 6.0, 12.0, 12.0);
                gfx.fill_rounded_rect(ret_r, 6.0, Color::rgb(cur_rgb.0, cur_rgb.1, cur_rgb.2));
                gfx.stroke_rounded_rect(ret_r, 6.0, Color::rgb(255, 255, 255), 1.8);
                gfx.stroke_rounded_rect(ret_r.inset(-1.0, -1.0), 7.0, Color::rgba(0, 0, 0, 0.45), 1.0);
                push_hit(app, sv_r, HitAction::SettingsColorPickerSvStart, CursorKind::Pointer, None);

                let hue_r = Rect::new(inner_x, sv_r.y + sv_r.h + 10.0, inner_w, 10.0);
                *picker_hue_rect = hue_r;
                if app.color_picker_hue.is_none() {
                    let hw: u32 = 256;
                    let mut hbuf = vec![0u8; (hw * 4) as usize];
                    for i in 0..hw {
                        let hh = (i as f32 / (hw - 1) as f32) * 359.5;
                        let (rr, gg, bb) = crate::theme::hsv_to_rgb(hh, 1.0, 1.0);
                        let off = (i * 4) as usize;
                        hbuf[off] = bb;
                        hbuf[off + 1] = gg;
                        hbuf[off + 2] = rr;
                        hbuf[off + 3] = 255;
                    }
                    app.color_picker_hue = gfx.create_bitmap_from_bgra(hw, 1, &hbuf);
                }
                if let Some(ref h_bmp) = app.color_picker_hue {
                    gfx.draw_bitmap(h_bmp, hue_r, 1.0);
                }
                gfx.mask_rounded_corners(hue_r, 4.0, pop_bg);
                gfx.stroke_rounded_rect(hue_r, 4.0, pal.border_subtle, 1.0);
                let hx = hue_r.x + (picker_hsv.0 / 360.0).clamp(0.0, 1.0) * hue_r.w;
                let (hr, hg, hb) = crate::theme::hsv_to_rgb(picker_hsv.0, 1.0, 1.0);
                let h_thumb = Rect::new(hx - 7.0, hue_r.y + (hue_r.h - 14.0) * 0.5, 14.0, 14.0);
                gfx.fill_rounded_rect(h_thumb, 7.0, Color::rgb(hr, hg, hb));
                gfx.stroke_rounded_rect(h_thumb, 7.0, Color::rgb(255, 255, 255), 1.8);
                gfx.stroke_rounded_rect(h_thumb.inset(-1.0, -1.0), 8.0, Color::rgba(0, 0, 0, 0.4), 1.0);
                push_hit(
                    app,
                    Rect::new(hue_r.x, hue_r.y - 6.0, hue_r.w, hue_r.h + 12.0),
                    HitAction::SettingsColorPickerHueStart,
                    CursorKind::Pointer,
                    None,
                );

                let foot_y = hue_r.y + hue_r.h + 12.0;
                let preview_dot = Rect::new(inner_x, foot_y + 3.0, 20.0, 20.0);
                gfx.fill_rounded_rect(preview_dot, 10.0, Color::rgb(cur_rgb.0, cur_rgb.1, cur_rgb.2));
                gfx.stroke_rounded_rect(preview_dot, 10.0, pal.border_subtle, 1.0);

                let apply_w = 54.0;
                let hex_w = (inner_w - 28.0 - apply_w - 6.0).max(76.0);
                let hex_box = Rect::new(inner_x + 28.0, foot_y, hex_w, 26.0);
                let hex_focused = !*focus_search && custom_hex_input.focused;
                let hex_hov = modal_hovered(app, hex_box);
                gfx.fill_rounded_rect(hex_box, 5.0, if hex_focused { pal.bg_input_focus } else { inp_bg });
                gfx.stroke_rounded_rect(
                    hex_box,
                    5.0,
                    if hex_error.is_some() {
                        theme::ACCENT_RED
                    } else if hex_focused || hex_hov {
                        inp_focus
                    } else {
                        pal.border_subtle
                    },
                    if hex_error.is_some() { 1.5 } else { 1.0 },
                );
                custom_hex_input.draw(gfx, hex_box.inset(8.0, 0.0), FontKey::Mono115, pal);
                push_hit(app, hex_box, HitAction::SettingsFocusHex, CursorKind::Text, None);
                let hex_kbd_idx = app.settings_kbd_hits.len();
                app.settings_kbd_hits.push(SettingsKbdTarget {
                    action: HitAction::SettingsFocusHex,
                    left_action: None,
                    right_action: None,
                    scroll_range: None,
                    is_text_input: true,
                });
                if kbd_idx == Some(hex_kbd_idx) {
                    gfx.stroke_rounded_rect(hex_box, 5.0, focus_ring_col, 2.0);
                }

                let apply_r = Rect::new(hex_box.x + hex_box.w + 6.0, foot_y, apply_w, 26.0);
                draw_ui_button(app, gfx, apply_r, "Apply", UiBtnVariant::Secondary, true, pal);
                gfx.stroke_rounded_rect(apply_r, 5.0, pal.border_subtle, 1.0);
                push_hit(app, apply_r, HitAction::SettingsApplyCustomHex, CursorKind::Pointer, None);
                let apply_kbd_idx = app.settings_kbd_hits.len();
                app.settings_kbd_hits.push(SettingsKbdTarget {
                    action: HitAction::SettingsApplyCustomHex,
                    left_action: None,
                    right_action: None,
                    scroll_range: None,
                    is_text_input: false,
                });
                if kbd_idx == Some(apply_kbd_idx) {
                    gfx.stroke_rounded_rect(apply_r, 5.0, focus_ring_col, 2.0);
                }

                if let Some(err_msg) = hex_error.as_deref() {
                    gfx.draw_text(
                        err_msg,
                        Rect::new(hex_box.x, foot_y + 29.0, inner_w - 28.0, 15.0),
                        FontKey::Ui11,
                        theme::ACCENT_RED,
                        TextAlign::Left,
                    );
                }

                gfx.stroke_rounded_rect(dr, 8.0, card_border, 1.0);
            } else {
                *picker_sv_rect = Default::default();
                *picker_hue_rect = Default::default();
            }
        }
        ActiveModal::Confirm { title, message, confirm_label, danger, .. } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let mh = 166.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, title, None, pal);

            gfx.draw_text_wrapped(
                message,
                Rect::new(mr.x + 20.0, mr.y + 54.0, mw - 40.0, 56.0),
                FontKey::Ui125,
                pal.text_body,
            );

            let ok_w = (gfx.measure_text(confirm_label, FontKey::Ui12) + 26.0).max(86.0);
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - ok_w, mr.y + mh - 46.0, ok_w, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 66.0, mr.y + mh - 46.0, 66.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(
                app,
                gfx,
                ok_r,
                confirm_label,
                if *danger { UiBtnVariant::Danger } else { UiBtnVariant::Primary },
                true,
                pal,
            );
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::ConfirmSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::TransferConflict { conflict, apply_to_all } => {
            let mw = 520.0f32.min(win.w - 32.0);
            let mh = 286.0;
            let name = conflict
                .src_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Item");
            let dest_folder = conflict
                .dst_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("destination");
            let title = if conflict.is_dir {
                "Folder already exists"
            } else {
                "File conflict"
            };
            let sub = format!("'{name}' already exists in {dest_folder}");
            let mr = draw_modal_shell(app, gfx, win, mw, mh, title, Some(&sub), pal);
            let (_, border_dim, _, _, _) = modal_card_colors(pal);

            let fmt_unix = |secs: u64| -> String {
                if secs == 0 {
                    "—".into()
                } else {
                    crate::fs::format_exact_date(secs, true)
                }
            };
            let newer_src = conflict.src_modified_unix > conflict.dst_modified_unix;
            let newer_dst = conflict.dst_modified_unix > conflict.src_modified_unix;

            let card_w = ((mw - 52.0) * 0.5).max(160.0);
            let cards_y = mr.y + 68.0;
            let card_h = 98.0;
            let src_card = Rect::new(mr.x + 20.0, cards_y, card_w, card_h);
            let dst_card = Rect::new(mr.x + 32.0 + card_w, cards_y, card_w, card_h);

            for (card_r, heading, badge, sz, mt, full_p) in [
                (
                    src_card,
                    "Replacing with (Source)",
                    if newer_src { Some(("Newer", theme::ACCENT_CYAN)) } else { None },
                    conflict.src_size,
                    conflict.src_modified_unix,
                    &conflict.src_path,
                ),
                (
                    dst_card,
                    "Existing (Destination)",
                    if newer_dst { Some(("Newer", theme::ACCENT_AMBER)) } else { None },
                    conflict.dst_size,
                    conflict.dst_modified_unix,
                    &conflict.dst_path,
                ),
            ] {
                gfx.fill_rounded_rect(card_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(card_r, 8.0, border_dim, 1.0);
                gfx.draw_text(heading, Rect::new(card_r.x + 12.0, card_r.y + 10.0, card_r.w - 70.0, 16.0), FontKey::Ui115, pal.text_secondary, TextAlign::Left);
                if let Some((bl, bc)) = badge {
                    let bw = gfx.measure_text(bl, FontKey::Ui105Semi) + 10.0;
                    let br = Rect::new(card_r.x + card_r.w - 10.0 - bw, card_r.y + 9.0, bw, 17.0);
                    gfx.fill_rounded_rect(br, 4.0, bc.with_alpha(0.16));
                    gfx.draw_text(bl, br, FontKey::Ui105Semi, bc, TextAlign::Center);
                }
                let sz_lbl = if conflict.is_dir {
                    "Folder".into()
                } else {
                    format_size(sz)
                };
                gfx.draw_text(&sz_lbl, Rect::new(card_r.x + 12.0, card_r.y + 34.0, card_r.w - 24.0, 18.0), FontKey::Ui13, pal.text_primary, TextAlign::Left);
                gfx.draw_text(&format!("Modified: {}", fmt_unix(mt)), Rect::new(card_r.x + 12.0, card_r.y + 54.0, card_r.w - 24.0, 15.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
                let p_lbl = full_p.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                gfx.draw_text(&p_lbl, Rect::new(card_r.x + 12.0, card_r.y + 72.0, card_r.w - 24.0, 15.0), FontKey::Mono11, pal.text_dim, TextAlign::Left);
            }

            let cb_y = cards_y + card_h + 14.0;
            let cb_r = Rect::new(mr.x + 20.0, cb_y, mw - 40.0, 22.0);
            let cb_hov = modal_hovered(app, cb_r);
            draw_ui_checkbox(gfx, Rect::new(cb_r.x, cb_r.y + 4.0, 14.0, 14.0), *apply_to_all, cb_hov, pal);
            gfx.draw_text(
                "Do this for all remaining conflicts (A)",
                Rect::new(cb_r.x + 22.0, cb_r.y, cb_r.w - 22.0, cb_r.h),
                FontKey::Ui12,
                if cb_hov { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            push_hit(app, cb_r, HitAction::TransferConflictToggleApplyAll, CursorKind::Pointer, None);

            let fy = mr.y + mh - 46.0;
            let rep_w = 88.0;
            let skip_w = 72.0;
            let keep_w = 98.0;
            let cancel_w = 70.0;
            let rep_r = Rect::new(mr.x + mr.w - 20.0 - rep_w, fy, rep_w, 28.0);
            let keep_r = Rect::new(rep_r.x - 8.0 - keep_w, fy, keep_w, 28.0);
            let skip_r = Rect::new(keep_r.x - 8.0 - skip_w, fy, skip_w, 28.0);
            let cancel_r = Rect::new(mr.x + 20.0, fy, cancel_w, 28.0);

            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, skip_r, "Skip (S)", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, keep_r, "Keep Both (K)", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, rep_r, "Replace (R)", UiBtnVariant::Danger, true, pal);

            push_hit(app, cancel_r, HitAction::TransferConflictCancel, CursorKind::Pointer, None);
            push_hit(app, skip_r, HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::Skip), CursorKind::Pointer, None);
            push_hit(app, keep_r, HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::KeepBoth), CursorKind::Pointer, Some(&conflict.suggested_name).map(|_| "Keep both files"));
            push_hit(app, rep_r, HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::Replace), CursorKind::Pointer, None);
        }
        ActiveModal::GitConflict {
            repo_root,
            conflict_paths,
            active_file,
            data,
            loading,
            scroll_y,
            target_scroll_y,
            max_scroll,
            scroll_track,
        } => {
            let repo_root = repo_root.clone();
            let conflict_paths = conflict_paths.clone();
            let active_file = active_file.clone();
            let data = data.clone();
            let loading = *loading;
            let mw = 700.0f32.min(win.w - 32.0);
            let mh = 540.0f32.min(win.h - 32.0);
            let rel_title = active_file
                .strip_prefix(&repo_root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| {
                    active_file
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Conflict")
                        .to_string()
                });
            let op_now = app
                .active_pane()
                .git
                .as_ref()
                .filter(|g| g.root == repo_root)
                .and_then(|g| g.operation);
            let sub = if let Some(op) = op_now {
                format!("{} in progress • {}", op.label(), rel_title)
            } else {
                rel_title.clone()
            };
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Resolve Merge Conflicts", Some(&sub), pal);
            let (_, border_dim, _, _, _) = modal_card_colors(pal);

            let mut cy = mr.y + 66.0;
            if conflict_paths.len() > 1 {
                let mut px = mr.x + 20.0;
                for cp in &conflict_paths {
                    let lbl = cp.file_name().and_then(|s| s.to_str()).unwrap_or("file");
                    let pw = (gfx.measure_text(lbl, FontKey::Ui11) + 16.0).min(170.0);
                    if px + pw > mr.x + mw - 20.0 {
                        break;
                    }
                    let pr = Rect::new(px, cy, pw, 22.0);
                    let active = cp == &active_file;
                    let ph = modal_hovered(app, pr);
                    gfx.fill_rounded_rect(
                        pr,
                        5.0,
                        if active { pal.bg_selected } else if ph { pal.bg_hover } else { pal.bg_grid_card },
                    );
                    gfx.stroke_rounded_rect(pr, 5.0, if active { pal.text_muted } else { border_dim }, 1.0);
                    gfx.draw_text(
                        lbl,
                        pr,
                        FontKey::Ui11,
                        if active || ph { pal.text_primary } else { pal.text_secondary },
                        TextAlign::Center,
                    );
                    push_hit(app, pr, HitAction::GitConflictSelectFile(cp.clone()), CursorKind::Pointer, None);
                    px += pw + 6.0;
                }
                cy += 28.0;
            }

            let toolbar_r = Rect::new(mr.x + 20.0, cy, mw - 40.0, 26.0);
            let is_rebase = data.as_ref().is_some_and(|d| d.is_rebase);
            let (ours_lbl, theirs_lbl) = if is_rebase {
                ("Ours (Upstream)", "Theirs (Rebased)")
            } else {
                ("Ours (Current)", "Theirs (Incoming)")
            };
            let hint_txt = if conflict_paths.is_empty() {
                "All files resolved — ready to continue".to_string()
            } else {
                format!("{ours_lbl} vs {theirs_lbl}")
            };
            gfx.draw_text(&hint_txt, Rect::new(toolbar_r.x, toolbar_r.y, toolbar_r.w - 240.0, 26.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);

            if let Some(ref file) = data {
                if !file.is_binary && !file.chunks.is_empty() {
                    let mut bx = toolbar_r.x + toolbar_r.w;
                    for (lbl, ch) in [
                        ("All Both", crate::git::ConflictChoice::Both),
                        ("All Theirs", crate::git::ConflictChoice::Theirs),
                        ("All Ours", crate::git::ConflictChoice::Ours),
                    ] {
                        let bw = gfx.measure_text(lbl, FontKey::Ui11) + 14.0;
                        let br = Rect::new(bx - bw, toolbar_r.y + 1.0, bw, 24.0);
                        let bh = modal_hovered(app, br);
                        let bp = modal_pressed(app, br);
                        gfx.fill_rounded_rect(br, 5.0, if bp { pal.bg_pressed } else if bh { pal.bg_selected } else { pal.bg_hover });
                        gfx.stroke_rounded_rect(br, 5.0, border_dim, 1.0);
                        gfx.draw_text(lbl, br, FontKey::Ui11, if bh || bp { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                        push_hit(app, br, HitAction::GitConflictApplyAll(ch), CursorKind::Pointer, None);
                        bx -= bw + 6.0;
                    }
                }
            }
            cy += 32.0;

            let footer_h = 54.0;
            let body_r = Rect::new(mr.x + 20.0, cy, mw - 40.0, (mr.y + mh - footer_h - cy).max(80.0));
            gfx.fill_rounded_rect(body_r, 8.0, pal.bg_main);
            gfx.stroke_rounded_rect(body_r, 8.0, border_dim, 1.0);

            if conflict_paths.is_empty() {
                *max_scroll = 0.0;
                *scroll_y = 0.0;
                *target_scroll_y = 0.0;
                gfx.draw_text(
                    "All conflicts are resolved and staged.",
                    body_r,
                    FontKey::Ui125,
                    theme::ACCENT_GREEN,
                    TextAlign::Center,
                );
            } else if loading {
                *max_scroll = 0.0;
                gfx.draw_text("Loading conflicted file…", body_r, FontKey::Ui12, pal.text_muted, TextAlign::Center);
            } else if let Some(ref file) = data {
                if file.is_binary || file.chunks.is_empty() || file.raw_error.is_some() {
                    *max_scroll = 0.0;
                    let msg = if let Some(ref err) = file.raw_error {
                        format!("Unreadable conflict ({err}) — pick Ours or Theirs")
                    } else if file.is_binary {
                        "Binary file conflict — choose which version to keep".to_string()
                    } else {
                        "No inline conflict markers (modify/delete conflict) — choose Ours or Theirs".to_string()
                    };
                    gfx.draw_text(&msg, Rect::new(body_r.x + 16.0, body_r.y + 34.0, body_r.w - 32.0, 22.0), FontKey::Ui12, pal.text_secondary, TextAlign::Center);
                    let bw = 132.0;
                    let b_ours = Rect::new(body_r.x + body_r.w * 0.5 - bw - 8.0, body_r.y + 72.0, bw, 30.0);
                    let b_theirs = Rect::new(body_r.x + body_r.w * 0.5 + 8.0, body_r.y + 72.0, bw, 30.0);
                    draw_ui_button(app, gfx, b_ours, "Accept Ours", UiBtnVariant::Secondary, true, pal);
                    draw_ui_button(app, gfx, b_theirs, "Accept Theirs", UiBtnVariant::Secondary, true, pal);
                    push_hit(app, b_ours, HitAction::GitResolveFileChoice { repo_root: repo_root.clone(), path: active_file.clone(), choice: crate::git::ConflictChoice::Ours }, CursorKind::Pointer, None);
                    push_hit(app, b_theirs, HitAction::GitResolveFileChoice { repo_root: repo_root.clone(), path: active_file.clone(), choice: crate::git::ConflictChoice::Theirs }, CursorKind::Pointer, None);
                } else {
                    let line_h = 17.0;
                    let card_hdr_h = 30.0;
                    let sub_hdr_h = 20.0;
                    let mut total_h = 12.0;
                    for ch in &file.chunks {
                        let o_cnt = ch.ours_lines.len().max(1);
                        let t_cnt = ch.theirs_lines.len().max(1);
                        let b_cnt = ch.base_lines.as_ref().map(|b| b.len()).unwrap_or(0);
                        let ch_h = card_hdr_h
                            + sub_hdr_h
                            + o_cnt as f32 * line_h
                            + if b_cnt > 0 { sub_hdr_h + b_cnt as f32 * line_h } else { 0.0 }
                            + sub_hdr_h
                            + t_cnt as f32 * line_h
                            + 10.0;
                        total_h += ch_h + 10.0;
                    }
                    total_h += 8.0;

                    let mscroll = (total_h - body_r.h).max(0.0);
                    *max_scroll = mscroll;
                    *scroll_y = (*scroll_y).clamp(0.0, mscroll);
                    *target_scroll_y = (*target_scroll_y).clamp(0.0, mscroll);
                    let cur_sy = *scroll_y;
                    let inner_w_c = body_r.w - 28.0;

                    gfx.push_clip(body_r.inset(1.0, 1.0));
                    let mut y_cur = body_r.y + 12.0 - cur_sy;
                    for ch in &file.chunks {
                        let o_cnt = ch.ours_lines.len().max(1);
                        let t_cnt = ch.theirs_lines.len().max(1);
                        let b_cnt = ch.base_lines.as_ref().map(|b| b.len()).unwrap_or(0);
                        let card_h = card_hdr_h
                            + sub_hdr_h
                            + o_cnt as f32 * line_h
                            + if b_cnt > 0 { sub_hdr_h + b_cnt as f32 * line_h } else { 0.0 }
                            + sub_hdr_h
                            + t_cnt as f32 * line_h
                            + 10.0;

                        if y_cur + card_h >= body_r.y && y_cur <= body_r.y + body_r.h {
                            let cr = Rect::new(body_r.x + 10.0, y_cur, inner_w_c, card_h);
                            gfx.fill_rounded_rect(cr, 7.0, pal.bg_grid_card);
                            gfx.stroke_rounded_rect(cr, 7.0, border_dim, 1.0);

                            let hdr_lbl = format!("Conflict #{}  •  Line {}", ch.index + 1, ch.start_line);
                            gfx.draw_text(&hdr_lbl, Rect::new(cr.x + 12.0, cr.y, cr.w - 270.0, card_hdr_h), FontKey::Ui115, pal.text_primary, TextAlign::Left);

                            let mut bx = cr.x + cr.w - 8.0;
                            for (lbl, choice, col) in [
                                ("Both", crate::git::ConflictChoice::Both, theme::ACCENT_CYAN),
                                ("Theirs", crate::git::ConflictChoice::Theirs, theme::ACCENT_AMBER),
                                ("Ours", crate::git::ConflictChoice::Ours, theme::ACCENT_GREEN),
                            ] {
                                let bw = gfx.measure_text(lbl, FontKey::Ui11) + 14.0;
                                let br = Rect::new(bx - bw, cr.y + 4.0, bw, 22.0);
                                let selected = ch.choice == Some(choice);
                                let bh = modal_hovered(app, br);
                                let bp = modal_pressed(app, br);
                                gfx.fill_rounded_rect(
                                    br,
                                    5.0,
                                    if selected {
                                        col.with_alpha(0.22)
                                    } else if bp {
                                        pal.bg_pressed
                                    } else if bh {
                                        pal.bg_hover
                                    } else {
                                        pal.bg_main
                                    },
                                );
                                gfx.stroke_rounded_rect(br, 5.0, if selected { col } else { border_dim }, 1.0);
                                gfx.draw_text(
                                    lbl,
                                    br,
                                    FontKey::Ui11,
                                    if selected { col } else if bh { pal.text_primary } else { pal.text_secondary },
                                    TextAlign::Center,
                                );
                                let by0 = br.y.max(body_r.y);
                                let by1 = (br.y + br.h).min(body_r.y + body_r.h);
                                if by1 > by0 {
                                    push_hit(app, Rect::new(br.x, by0, br.w, by1 - by0), HitAction::GitConflictChunkChoice(ch.index, choice), CursorKind::Pointer, None);
                                }
                                bx -= bw + 5.0;
                            }

                            let mut ly = cr.y + card_hdr_h;
                            gfx.draw_line(cr.x + 1.0, ly, cr.x + cr.w - 1.0, ly, border_dim, 1.0);

                            let ours_sel = matches!(ch.choice, Some(crate::git::ConflictChoice::Ours | crate::git::ConflictChoice::Both));
                            let ours_tint = if ours_sel { theme::ACCENT_GREEN.with_alpha(0.11) } else { theme::ACCENT_GREEN.with_alpha(0.05) };
                            gfx.fill_rect(Rect::new(cr.x + 1.0, ly, cr.w - 2.0, sub_hdr_h + o_cnt as f32 * line_h), ours_tint);
                            let olbl = if ch.ours_label.is_empty() { ours_lbl.to_string() } else { format!("{ours_lbl}: {}", ch.ours_label) };
                            gfx.draw_text(&olbl, Rect::new(cr.x + 12.0, ly, cr.w - 24.0, sub_hdr_h), FontKey::Ui105Semi, theme::ACCENT_GREEN, TextAlign::Left);
                            ly += sub_hdr_h;
                            for i in 0..o_cnt {
                                let txt = ch.ours_lines.get(i).map(|s| s.as_str()).unwrap_or("");
                                gfx.draw_text(txt, Rect::new(cr.x + 16.0, ly, cr.w - 28.0, line_h), FontKey::Mono11, pal.text_primary, TextAlign::Left);
                                ly += line_h;
                            }

                            if let Some(ref base) = ch.base_lines {
                                gfx.fill_rect(Rect::new(cr.x + 1.0, ly, cr.w - 2.0, sub_hdr_h + base.len() as f32 * line_h), pal.bg_main.with_alpha(0.35));
                                gfx.draw_text("Base (Common Ancestor)", Rect::new(cr.x + 12.0, ly, cr.w - 24.0, sub_hdr_h), FontKey::Ui105Semi, pal.text_dim, TextAlign::Left);
                                ly += sub_hdr_h;
                                for bl in base {
                                    gfx.draw_text(bl, Rect::new(cr.x + 16.0, ly, cr.w - 28.0, line_h), FontKey::Mono11, pal.text_muted, TextAlign::Left);
                                    ly += line_h;
                                }
                            }

                            let theirs_sel = matches!(ch.choice, Some(crate::git::ConflictChoice::Theirs | crate::git::ConflictChoice::Both));
                            let theirs_tint = if theirs_sel { theme::ACCENT_CYAN.with_alpha(0.11) } else { theme::ACCENT_AMBER.with_alpha(0.05) };
                            let theirs_col = if theirs_sel { theme::ACCENT_CYAN } else { theme::ACCENT_AMBER };
                            gfx.fill_rect(Rect::new(cr.x + 1.0, ly, cr.w - 2.0, sub_hdr_h + t_cnt as f32 * line_h), theirs_tint);
                            let tlbl = if ch.theirs_label.is_empty() { theirs_lbl.to_string() } else { format!("{theirs_lbl}: {}", ch.theirs_label) };
                            gfx.draw_text(&tlbl, Rect::new(cr.x + 12.0, ly, cr.w - 24.0, sub_hdr_h), FontKey::Ui105Semi, theirs_col, TextAlign::Left);
                            ly += sub_hdr_h;
                            for i in 0..t_cnt {
                                let txt = ch.theirs_lines.get(i).map(|s| s.as_str()).unwrap_or("");
                                gfx.draw_text(txt, Rect::new(cr.x + 16.0, ly, cr.w - 28.0, line_h), FontKey::Mono11, pal.text_primary, TextAlign::Left);
                                ly += line_h;
                            }
                        }

                        y_cur += card_h + 10.0;
                    }
                    gfx.pop_clip();
                    *scroll_track = Rect::new(body_r.x + body_r.w - 10.0, body_r.y + 4.0, 6.0, body_r.h - 8.0);
                    draw_scrollbar_interactive(app, gfx, body_r, total_h, cur_sy, Some(ScrollTarget::GitConflictModal), pal);
                }
            }

            let fy = mr.y + mh - 42.0;
            let resolved_n = data.as_ref().map(|f| f.chunks.iter().filter(|c| c.choice.is_some()).count()).unwrap_or(0);
            let total_n = data.as_ref().map(|f| f.chunks.len()).unwrap_or(0);
            let ready_save = total_n > 0 && resolved_n == total_n;

            let status_s = if conflict_paths.is_empty() {
                "0 remaining conflicts".to_string()
            } else if total_n > 0 {
                format!("{resolved_n} / {total_n} conflicts chosen in file")
            } else {
                format!("{} remaining conflicted file(s)", conflict_paths.len())
            };
            gfx.draw_text(&status_s, Rect::new(mr.x + 20.0, fy, 240.0, 28.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);

            let mut fx = mr.x + mr.w - 20.0;
            if conflict_paths.is_empty() && op_now.is_some() {
                let cw = 132.0;
                let cr = Rect::new(fx - cw, fy, cw, 28.0);
                let clbl = format!("Continue {}", op_now.unwrap().noun());
                draw_ui_button(app, gfx, cr, &clbl, UiBtnVariant::Primary, true, pal);
                push_hit(app, cr, HitAction::GitOperationContinue(repo_root.clone()), CursorKind::Pointer, None);
                fx -= cw + 8.0;
            } else if ready_save {
                let sw = 152.0;
                let sr = Rect::new(fx - sw, fy, sw, 28.0);
                draw_ui_button(app, gfx, sr, "Mark Resolved & Stage", UiBtnVariant::Primary, true, pal);
                push_hit(app, sr, HitAction::GitConflictSaveFile, CursorKind::Pointer, None);
                fx -= sw + 8.0;
            }
            if op_now.is_some() {
                let aw = 104.0;
                let ar = Rect::new(fx - aw, fy, aw, 28.0);
                let albl = format!("Abort {}", op_now.unwrap().noun());
                draw_ui_button(app, gfx, ar, &albl, UiBtnVariant::Danger, true, pal);
                push_hit(app, ar, HitAction::GitOperationAbort(repo_root.clone()), CursorKind::Pointer, None);
                fx -= aw + 8.0;
            }
            let _ = fx;
            let close_r = Rect::new(mr.x + 258.0, fy, 68.0, 28.0);
            draw_ui_button(app, gfx, close_r, "Close", UiBtnVariant::Secondary, true, pal);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);
        }
        ActiveModal::InitialSetup {
            step,
            win_e,
            spotlight,
            spotlight_autostart,
            spotlight_hotkey,
            recording_hotkey,
        } => {
            use crate::theme::{DefaultViewPreset, RowDensity, ThemeMode};

            let cur_step = (*step).min(2);
            let mw = 560.0f32.min((win.w - 28.0).max(320.0));
            let mh = 402.0f32.min((win.h - 24.0).max(320.0));
            let mt = modal_anim_t(app);
            let dy = 6.0 * (1.0 - mt);
            let mr = Rect::new(((win.w - mw) * 0.5).round(), ((win.h - mh) * 0.5 + dy).round(), mw, mh);

            let modal_bg = if pal.is_dark { Color::rgb(0x23, 0x24, 0x28) } else { pal.bg_menu };
            gfx.fill_rounded_rect(mr, 12.0, modal_bg.with_alpha(modal_bg.a * mt));
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu.with_alpha(pal.border_menu.a * mt), 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.push_clip(mr);

            let logo_r = Rect::new(mr.x + 20.0, mr.y + 22.0, 22.0, 22.0);
            gfx.draw_velum_logo(logo_r, if pal.is_dark { Color::rgb(0xF3, 0xF3, 0xF3) } else { Color::rgb(0x18, 0x18, 0x1B) });

            let (step_title, step_sub) = match cur_step {
                0 => ("Welcome to Velum", "Fast native file management, Git workspace, and Spotlight for Windows"),
                1 => ("Connect Windows", "Bind system shortcuts now — every option stays reversible in Settings"),
                _ => ("Ready in seconds", "Three shortcuts that cover most daily workflows"),
            };
            let steps_total = 3usize;
            let dot_gap = 6.0_f32;
            let pill_w_active = 24.0_f32;
            let pill_w_idle = 12.0_f32;
            let close_r = Rect::new(mr.x + mr.w - 38.0, mr.y + 16.0, 24.0, 24.0);
            let steps_w = pill_w_active + pill_w_idle * (steps_total - 1) as f32 + dot_gap * (steps_total - 1) as f32;
            let mut sx = close_r.x - 14.0 - steps_w;
            for idx in 0..steps_total {
                let is_cur = idx as u8 == cur_step;
                let w = if is_cur { pill_w_active } else { pill_w_idle };
                let sr = Rect::new(sx, mr.y + 25.0, w, 6.0);
                let hit_r = Rect::new(sr.x - 3.0, sr.y - 6.0, sr.w + 6.0, 18.0);
                let p_hov = modal_hovered(app, hit_r);
                let fill = if is_cur {
                    app.settings.selection_accent.swatch_color(pal.is_dark)
                } else if p_hov {
                    pal.text_primary
                } else if (idx as u8) < cur_step {
                    pal.text_secondary
                } else {
                    pal.border_menu
                };
                gfx.fill_rounded_rect(sr, 3.0, fill);
                push_hit(app, hit_r, HitAction::InitialSetupStep(idx as u8), CursorKind::Pointer, None);
                sx += w + dot_gap;
            }

            let c_hov = modal_hovered(app, close_r);
            let c_press = modal_pressed(app, close_r);
            if let Some(bg) = interactive_bg(c_hov, c_press, false, false, pal) {
                gfx.fill_rounded_rect(close_r, 6.0, bg);
            }
            gfx.draw_text(theme::icons::CLOSE, close_r, FontKey::Icon10, if c_hov || c_press { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
            push_hit(app, close_r, HitAction::InitialSetupDecision(false), CursorKind::Pointer, Some("Skip setup"));

            let title_max_w = (close_r.x - 14.0 - steps_w - (mr.x + 58.0)).max(90.0);
            gfx.draw_text(step_title, Rect::new(mr.x + 52.0, mr.y + 15.0, title_max_w, 20.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            gfx.draw_text(step_sub, Rect::new(mr.x + 52.0, mr.y + 37.0, (mr.w - 72.0).max(80.0), 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
            gfx.draw_line(mr.x + 1.0, mr.y + 66.0, mr.x + mr.w - 1.0, mr.y + 66.0, pal.border_subtle, 1.0);

            let card_bg = if pal.is_dark { Color::rgba(255, 255, 255, 0.048) } else { Color::rgba(0, 0, 0, 0.032) };
            let card_hover_bg = if pal.is_dark { Color::rgba(255, 255, 255, 0.072) } else { Color::rgba(0, 0, 0, 0.052) };
            let card_border = if pal.is_dark { Color::rgba(255, 255, 255, 0.09) } else { Color::rgba(0, 0, 0, 0.095) };

            let body_clip = Rect::new(mr.x + 1.0, mr.y + 67.0, (mr.w - 2.0).max(1.0), (mh - 67.0 - 56.0).max(1.0));
            let push_body_hit = |app: &mut VelumApp, r: Rect, act: HitAction, cur: CursorKind, tip: Option<&'static str>| {
                let y0 = r.y.max(body_clip.y);
                let y1 = (r.y + r.h).min(body_clip.y + body_clip.h);
                if y1 > y0 {
                    push_hit(app, Rect::new(r.x, y0, r.w, y1 - y0), act, cur, tip);
                }
            };

            gfx.push_clip(body_clip);

            let body_x = mr.x + 22.0;
            let body_w = (mr.w - 44.0).max(120.0);
            let mut y = mr.y + 84.0;

            let draw_seg_row = |app: &mut VelumApp,
                                gfx: &Renderer,
                                ry: f32,
                                title: &str,
                                sub: &str,
                                opts: Vec<(&str, bool, HitAction)>| {
                let rr = Rect::new(body_x, ry, body_w, 64.0);
                gfx.fill_rounded_rect(rr, 8.0, card_bg);
                gfx.stroke_rounded_rect(rr, 8.0, card_border, 1.0);
                let per_opt_w = if opts.len() >= 4 { 64.0 } else { 72.0 };
                let ctrl_w = (opts.len() as f32 * per_opt_w).min((body_w * 0.56).max(160.0));
                let lbl_w = (body_w - ctrl_w - 36.0).max(80.0);
                gfx.draw_text(title, Rect::new(rr.x + 14.0, rr.y + 12.0, lbl_w, 18.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                gfx.draw_text(sub, Rect::new(rr.x + 14.0, rr.y + 32.0, lbl_w, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
                let n = opts.len().max(1);
                let gap = 4.0_f32;
                let ox0 = rr.x + rr.w - 12.0 - ctrl_w;
                let oy = rr.y + (rr.h - 26.0) * 0.5;
                let ow = (ctrl_w - gap * (n - 1) as f32) / n as f32;
                let tray_r = Rect::new(ox0 - 3.0, oy - 3.0, ctrl_w + 6.0, 32.0);
                gfx.fill_rounded_rect(tray_r, 8.0, pal.bg_input);
                for (i, (olbl, active, act)) in opts.into_iter().enumerate() {
                    let sr = Rect::new(ox0 + i as f32 * (ow + gap), oy, ow, 26.0);
                    let hov = modal_hovered(app, sr);
                    let press = modal_pressed(app, sr);
                    if active {
                        gfx.fill_rounded_rect(sr, 6.0, pal.bg_selected);
                        gfx.stroke_rounded_rect(sr, 6.0, pal.border_selected, 1.0);
                    } else if press {
                        gfx.fill_rounded_rect(sr, 6.0, pal.bg_pressed);
                    } else if hov {
                        gfx.fill_rounded_rect(sr, 6.0, pal.bg_hover);
                    }
                    gfx.draw_text(olbl, sr, FontKey::Ui115, if active || hov || press { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
                    push_body_hit(app, sr, act, CursorKind::Pointer, None);
                }
            };

            match cur_step {
                0 => {
                    draw_seg_row(
                        app,
                        gfx,
                        y,
                        "Theme",
                        "Match Windows or force Dark / Light Mica live",
                        vec![
                            ("System", app.settings.theme_mode == ThemeMode::System, HitAction::SettingsSetThemeMode(ThemeMode::System)),
                            ("Dark", app.settings.theme_mode == ThemeMode::Dark, HitAction::SettingsSetThemeMode(ThemeMode::Dark)),
                            ("Light", app.settings.theme_mode == ThemeMode::Light, HitAction::SettingsSetThemeMode(ThemeMode::Light)),
                        ],
                    );
                    y += 76.0;
                    draw_seg_row(
                        app,
                        gfx,
                        y,
                        "Folder layout",
                        "Default view preset when browsing folders",
                        vec![
                            ("Details", app.settings.default_view_mode == DefaultViewPreset::Details, HitAction::InitialSetupSetDefaultView(DefaultViewPreset::Details)),
                            ("List", app.settings.default_view_mode == DefaultViewPreset::List, HitAction::InitialSetupSetDefaultView(DefaultViewPreset::List)),
                            ("Tiles", app.settings.default_view_mode == DefaultViewPreset::Tiles, HitAction::InitialSetupSetDefaultView(DefaultViewPreset::Tiles)),
                            ("Columns", app.settings.default_view_mode == DefaultViewPreset::Columns, HitAction::InitialSetupSetDefaultView(DefaultViewPreset::Columns)),
                        ],
                    );
                    y += 76.0;
                    draw_seg_row(
                        app,
                        gfx,
                        y,
                        "Row density",
                        "Vertical padding across file lists",
                        vec![
                            ("Compact", app.settings.row_density == RowDensity::Compact, HitAction::SettingsSetRowDensity(RowDensity::Compact)),
                            ("Default", app.settings.row_density == RowDensity::Default, HitAction::SettingsSetRowDensity(RowDensity::Default)),
                            ("Relaxed", app.settings.row_density == RowDensity::Relaxed, HitAction::SettingsSetRowDensity(RowDensity::Relaxed)),
                        ],
                    );
                }
                1 => {
                    let row_h = 62.0_f32;
                    let step_y = 74.0_f32;
                    let win_e_r = Rect::new(body_x, y, body_w, row_h);
                    let we_hov = modal_hovered(app, win_e_r);
                    let we_press = modal_pressed(app, win_e_r);
                    gfx.fill_rounded_rect(win_e_r, 8.0, if we_press { pal.bg_pressed } else if we_hov { card_hover_bg } else { card_bg });
                    gfx.stroke_rounded_rect(win_e_r, 8.0, if *win_e { pal.border_selected } else { card_border }, 1.0);
                    draw_ui_checkbox(gfx, Rect::new(win_e_r.x + 14.0, win_e_r.y + 14.0, 14.0, 14.0), *win_e, we_hov || we_press, pal);
                    gfx.draw_text("Replace Windows File Explorer (Win + E)", Rect::new(win_e_r.x + 38.0, win_e_r.y + 11.0, (win_e_r.w - 52.0).max(80.0), 18.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                    gfx.draw_text("Opens Velum on Win+E. Reversible anytime in Settings or --restore-explorer.", Rect::new(win_e_r.x + 38.0, win_e_r.y + 31.0, (win_e_r.w - 52.0).max(80.0), 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
                    push_body_hit(app, win_e_r, HitAction::InitialSetupToggleWinE, CursorKind::Pointer, None);
                    y += step_y;

                    let sp_r = Rect::new(body_x, y, body_w, row_h);
                    let sp_check_r = Rect::new(sp_r.x, sp_r.y, (sp_r.w - 146.0).max(80.0), sp_r.h);
                    let sp_hov = modal_hovered(app, sp_check_r);
                    let sp_press = modal_pressed(app, sp_check_r);
                    gfx.fill_rounded_rect(sp_r, 8.0, if sp_press { pal.bg_pressed } else if sp_hov { card_hover_bg } else { card_bg });
                    gfx.stroke_rounded_rect(sp_r, 8.0, if *spotlight { pal.border_selected } else { card_border }, 1.0);
                    draw_ui_checkbox(gfx, Rect::new(sp_r.x + 14.0, sp_r.y + 14.0, 14.0, 14.0), *spotlight, sp_hov || sp_press, pal);
                    gfx.draw_text("Enable Global Spotlight Launcher", Rect::new(sp_r.x + 38.0, sp_r.y + 11.0, (sp_check_r.w - 44.0).max(60.0), 18.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                    gfx.draw_text("Click the shortcut pill to customize keybind", Rect::new(sp_r.x + 38.0, sp_r.y + 31.0, (sp_check_r.w - 44.0).max(60.0), 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
                    push_body_hit(app, sp_check_r, HitAction::InitialSetupToggleSpotlight, CursorKind::Pointer, None);
                    let hk_pill = Rect::new(sp_r.x + sp_r.w - 138.0, sp_r.y + (row_h - 26.0) * 0.5, 124.0, 26.0);
                    if *spotlight || *recording_hotkey {
                        draw_hotkey_recorder_pill(
                            app,
                            gfx,
                            hk_pill,
                            spotlight_hotkey,
                            *recording_hotkey,
                            Some((body_clip.y, body_clip.y + body_clip.h)),
                            pal,
                        );
                    } else {
                        let hk_hov = modal_hovered(app, hk_pill);
                        let hk_press = modal_pressed(app, hk_pill);
                        let hk_fill = if hk_press {
                            pal.bg_pressed
                        } else if hk_hov {
                            pal.bg_hover
                        } else {
                            pal.bg_input.with_alpha(pal.bg_input.a * 0.6)
                        };
                        let hk_stroke = if hk_hov {
                            card_border
                        } else {
                            pal.border_subtle.with_alpha(pal.border_subtle.a * 0.6)
                        };
                        let hk_fg = if hk_hov || hk_press {
                            pal.text_secondary
                        } else {
                            pal.text_muted
                        };
                        gfx.fill_rounded_rect(hk_pill, 6.0, hk_fill);
                        gfx.stroke_rounded_rect(hk_pill, 6.0, hk_stroke, 1.0);
                        gfx.draw_text(spotlight_hotkey, hk_pill.inset(6.0, 0.0), FontKey::Mono11, hk_fg, TextAlign::Center);
                        push_body_hit(
                            app,
                            hk_pill,
                            HitAction::ToggleSpotlightHotkeyRecord,
                            CursorKind::Pointer,
                            Some("Click to enable Spotlight and set shortcut"),
                        );
                    }
                    y += step_y;

                    let auto_r = Rect::new(body_x, y, body_w, row_h);
                    let auto_hov = modal_hovered(app, auto_r);
                    let auto_press = modal_pressed(app, auto_r);
                    gfx.fill_rounded_rect(auto_r, 8.0, if auto_press { pal.bg_pressed } else if auto_hov { card_hover_bg } else { card_bg });
                    gfx.stroke_rounded_rect(auto_r, 8.0, if *spotlight_autostart { pal.border_selected } else { card_border }, 1.0);
                    draw_ui_checkbox(gfx, Rect::new(auto_r.x + 14.0, auto_r.y + 14.0, 14.0, 14.0), *spotlight_autostart, auto_hov || auto_press, pal);
                    gfx.draw_text("Start Spotlight on Windows login", Rect::new(auto_r.x + 38.0, auto_r.y + 11.0, (auto_r.w - 52.0).max(80.0), 18.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                    gfx.draw_text("Keeps instant launcher warm in background (<60ms invoke)", Rect::new(auto_r.x + 38.0, auto_r.y + 31.0, (auto_r.w - 52.0).max(80.0), 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
                    push_body_hit(app, auto_r, HitAction::InitialSetupToggleSpotlightAutostart, CursorKind::Pointer, None);
                }
                _ => {
                    let tips: &[(&str, &str, &str, &str)] = &[
                        (theme::icons::SEARCH, "Command Palette & Instant Search", "Jump to commands, calculate units/dates/currencies, timers, and emojis.", "Ctrl+K"),
                        (theme::icons::SPLIT, "Dual Pane, Tabs & Fast Transfers", "Side-by-side folders with Miller Columns, cut-fading, and speed graphs.", "Ctrl+\\"),
                        (theme::icons::GIT_BRANCH, "Quick Preview, Archives & Git", "Inspect media/PDFs, browse .zip/.7z/.iso, and stage/diff/commit natively.", "Space"),
                    ];
                    let badge_bg = theme::ACCENT_CYAN.with_alpha(if pal.is_dark { 0.16 } else { 0.10 });
                    let badge_border = theme::ACCENT_CYAN.with_alpha(if pal.is_dark { 0.28 } else { 0.22 });
                    for (ic, title, desc, keys) in tips {
                        let cr = Rect::new(body_x, y, body_w, 68.0);
                        let c_hov = modal_hovered(app, cr);
                        gfx.fill_rounded_rect(cr, 8.0, if c_hov { card_hover_bg } else { card_bg });
                        gfx.stroke_rounded_rect(cr, 8.0, if c_hov { pal.border_menu } else { card_border }, 1.0);
                        push_body_hit(app, cr, HitAction::Noop, CursorKind::Arrow, None);
                        let badge_r = Rect::new(cr.x + 14.0, cr.y + 12.0, 28.0, 28.0);
                        gfx.fill_rounded_rect(badge_r, 7.0, badge_bg);
                        gfx.stroke_rounded_rect(badge_r, 7.0, badge_border, 1.0);
                        gfx.draw_text(ic, badge_r, FontKey::Icon14, theme::ACCENT_CYAN, TextAlign::Center);
                        let kw = (gfx.measure_text(keys, FontKey::Mono11) + 16.0).max(52.0);
                        let kr = Rect::new(cr.x + cr.w - 14.0 - kw, cr.y + 14.0, kw, 24.0);
                        gfx.fill_rounded_rect(kr, 5.0, pal.bg_input);
                        gfx.stroke_rounded_rect(kr, 5.0, card_border, 1.0);
                        gfx.draw_text(keys, kr, FontKey::Mono11, pal.text_primary, TextAlign::Center);
                        gfx.draw_text(title, Rect::new(cr.x + 52.0, cr.y + 16.0, (kr.x - cr.x - 60.0).max(80.0), 20.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                        gfx.draw_text(desc, Rect::new(cr.x + 52.0, cr.y + 40.0, (cr.w - 66.0).max(80.0), 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
                        y += 80.0;
                    }
                }
            }

            gfx.pop_clip();

            gfx.draw_line(mr.x + 1.0, mr.y + mh - 56.0, mr.x + mr.w - 1.0, mr.y + mh - 56.0, pal.border_subtle, 1.0);
            let fy = mr.y + mh - 42.0;
            let skip_r = Rect::new(mr.x + 20.0, fy, 64.0, 28.0);
            draw_ui_button(app, gfx, skip_r, "Skip", UiBtnVariant::Ghost, true, pal);
            push_hit(app, skip_r, HitAction::InitialSetupDecision(false), CursorKind::Pointer, None);

            let primary_lbl = if cur_step == 2 { "Start Using Velum" } else { "Continue" };
            let primary_w = if cur_step == 2 { 134.0 } else { 96.0 };
            let ok_r = Rect::new(mr.x + mr.w - 20.0 - primary_w, fy, primary_w, 28.0);
            draw_ui_button(
                app,
                gfx,
                ok_r,
                primary_lbl,
                UiBtnVariant::Primary,
                true,
                pal,
            );
            push_hit(
                app,
                ok_r,
                if cur_step == 2 {
                    HitAction::InitialSetupDecision(true)
                } else {
                    HitAction::InitialSetupStep(cur_step + 1)
                },
                CursorKind::Pointer,
                None,
            );
            if cur_step > 0 {
                let back_r = Rect::new(ok_r.x - 8.0 - 68.0, fy, 68.0, 28.0);
                draw_ui_button(app, gfx, back_r, "Back", UiBtnVariant::Secondary, true, pal);
                push_hit(app, back_r, HitAction::InitialSetupStep(cur_step - 1), CursorKind::Pointer, None);
            }

            gfx.pop_clip();
        }
        ActiveModal::SmbAuth { unc, user_input, pass_input, focus_field, error, .. } => {
            let mw = 420.0f32.min(win.w - 32.0);
            let mh = if error.is_some() { 268.0 } else { 244.0 };
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Network Credentials", Some(unc.as_str()), pal);
            let mut y = mr.y + 72.0;
            let u_r = Rect::new(mr.x + 20.0, y, mw - 40.0, 32.0);
            gfx.fill_rounded_rect(u_r, 6.0, if *focus_field == 0 { pal.bg_input_focus } else { pal.bg_input });
            gfx.stroke_rounded_rect(u_r, 6.0, if *focus_field == 0 { pal.border_focus } else { pal.border_subtle }, 1.0);
            user_input.draw(gfx, u_r.inset(10.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, u_r, HitAction::SmbAuthField(0), CursorKind::Text, None);
            y += 42.0;

            let p_r = Rect::new(mr.x + 20.0, y, mw - 40.0, 32.0);
            gfx.fill_rounded_rect(p_r, 6.0, if *focus_field == 1 { pal.bg_input_focus } else { pal.bg_input });
            gfx.stroke_rounded_rect(p_r, 6.0, if *focus_field == 1 { pal.border_focus } else { pal.border_subtle }, 1.0);
            pass_input.draw(gfx, p_r.inset(10.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, p_r, HitAction::SmbAuthField(1), CursorKind::Text, None);
            y += 42.0;

            if let Some(err) = error {
                gfx.draw_text(err, Rect::new(mr.x + 20.0, y, mw - 40.0, 18.0), FontKey::Ui115, theme::ACCENT_RED, TextAlign::Left);
            }
            let ok_r = Rect::new(mr.x + mw - 20.0 - 90.0, mr.y + mh - 46.0, 90.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 68.0, ok_r.y, 68.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Connect", UiBtnVariant::Primary, true, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::SmbAuthSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::CompressArchive { sources, name_input, dest_dir, format, store_only, password_input, focus_field } => {
            use crate::fs::archive::ArchiveFormat;
            let mw = 460.0f32.min(win.w - 32.0);
            let mh = 292.0;
            let sub = format!("{} item(s) -> {}", sources.len(), dest_dir.display());
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Compress to Archive", Some(&sub), pal);
            let mut y = mr.y + 70.0;

            gfx.draw_text("Archive name", Rect::new(mr.x + 20.0, y, mw - 40.0, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
            y += 20.0;
            let n_r = Rect::new(mr.x + 20.0, y, mw - 40.0, 32.0);
            gfx.fill_rounded_rect(n_r, 6.0, if *focus_field == 0 { pal.bg_input_focus } else { pal.bg_input });
            gfx.stroke_rounded_rect(n_r, 6.0, if *focus_field == 0 { pal.border_focus } else { pal.border_subtle }, 1.0);
            name_input.draw(gfx, n_r.inset(10.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, n_r, HitAction::CompressField(0), CursorKind::Text, None);
            y += 42.0;

            let mut fx = mr.x + 20.0;
            for (fmt, lbl) in [(ArchiveFormat::Zip, ".zip"), (ArchiveFormat::SevenZip, ".7z"), (ArchiveFormat::TarGz, ".tar.gz"), (ArchiveFormat::Tar, ".tar")] {
                let active = *format == fmt;
                let w = 62.0;
                let r = Rect::new(fx, y, w, 26.0);
                gfx.fill_rounded_rect(r, 5.0, if active { pal.bg_selected } else { pal.bg_input });
                gfx.stroke_rounded_rect(r, 5.0, if active { pal.border_focus } else { pal.border_subtle }, 1.0);
                gfx.draw_text(lbl, r, FontKey::Mono115, pal.text_primary, TextAlign::Center);
                push_hit(app, r, HitAction::CompressSetFormat(fmt), CursorKind::Pointer, None);
                fx += w + 6.0;
            }
            let st_r = Rect::new(mr.x + mw - 116.0, y, 96.0, 26.0);
            draw_ui_checkbox(gfx, Rect::new(st_r.x, st_r.y + 6.0, 14.0, 14.0), *store_only, modal_hovered(app, st_r), pal);
            gfx.draw_text("Store only", Rect::new(st_r.x + 20.0, st_r.y, 76.0, 26.0), FontKey::Ui115, pal.text_body, TextAlign::Left);
            push_hit(app, st_r, HitAction::CompressToggleStore, CursorKind::Pointer, None);
            y += 38.0;

            gfx.draw_text("Password (optional, .7z / .zip)", Rect::new(mr.x + 20.0, y, mw - 40.0, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
            y += 20.0;
            let p_r = Rect::new(mr.x + 20.0, y, mw - 40.0, 30.0);
            gfx.fill_rounded_rect(p_r, 6.0, if *focus_field == 1 { pal.bg_input_focus } else { pal.bg_input });
            gfx.stroke_rounded_rect(p_r, 6.0, if *focus_field == 1 { pal.border_focus } else { pal.border_subtle }, 1.0);
            password_input.draw(gfx, p_r.inset(10.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, p_r, HitAction::CompressField(1), CursorKind::Text, None);

            let ok_r = Rect::new(mr.x + mw - 20.0 - 94.0, mr.y + mh - 46.0, 94.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 68.0, ok_r.y, 68.0, 28.0);
            let can_ok = !name_input.text.trim().is_empty();
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Compress", UiBtnVariant::Primary, can_ok, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_ok { HitAction::CompressSubmit } else { HitAction::Noop }, if can_ok { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::SelectPattern { input, use_regex, .. } => {
            let mw = 400.0f32.min(win.w - 32.0);
            let mh = 186.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Select by Pattern", Some("Wildcards (*.rs, log_?) or Regex"), pal);
            let box_r = Rect::new(mr.x + 20.0, mr.y + 72.0, mw - 40.0, 32.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            input.draw(gfx, box_r.inset(10.0, 0.0), FontKey::Mono12, pal);
            let rx_r = Rect::new(mr.x + 20.0, mr.y + 114.0, 118.0, 24.0);
            draw_ui_checkbox(gfx, Rect::new(rx_r.x, rx_r.y + 5.0, 14.0, 14.0), *use_regex, modal_hovered(app, rx_r), pal);
            gfx.draw_text("Use Regex (Tab)", Rect::new(rx_r.x + 20.0, rx_r.y, 100.0, 24.0), FontKey::Ui115, pal.text_body, TextAlign::Left);
            push_hit(app, rx_r, HitAction::SelectPatternToggle, CursorKind::Pointer, None);

            let ok_r = Rect::new(mr.x + mw - 20.0 - 82.0, mr.y + mh - 46.0, 82.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 68.0, ok_r.y, 68.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Select", UiBtnVariant::Primary, true, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::SelectPatternSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::Permissions { path, info, scroll_y, target_scroll_y, max_scroll } => {
            let mw = 540.0f32.min(win.w - 32.0);
            let mh = 420.0f32.min(win.h - 48.0);
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "NTFS Permissions", Some(&path.to_string_lossy()), pal);
            let body_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mw - 40.0, mh - 124.0);
            gfx.fill_rounded_rect(body_r, 8.0, pal.bg_main);
            gfx.stroke_rounded_rect(body_r, 8.0, pal.border_subtle, 1.0);
            match info {
                Ok(perm) => {
                    let row_h = 22.0;
                    let total_h = (perm.entries.len() + 2) as f32 * row_h + 16.0;
                    let msc = (total_h - body_r.h).max(0.0);
                    *max_scroll = msc;
                    *scroll_y = (*scroll_y).clamp(0.0, msc);
                    *target_scroll_y = (*target_scroll_y).clamp(0.0, msc);
                    gfx.push_clip(body_r.inset(4.0, 4.0));
                    let mut ly = body_r.y + 10.0 - *scroll_y;
                    gfx.draw_text(&format!("Owner: {}", perm.owner), Rect::new(body_r.x + 12.0, ly, body_r.w - 24.0, row_h), FontKey::Ui12, pal.text_primary, TextAlign::Left);
                    ly += row_h + 6.0;
                    for ace in &perm.entries {
                        if ly + row_h >= body_r.y && ly <= body_r.y + body_r.h {
                            let line = format!("{}  ·  {}  ·  {}", ace.access_kind, ace.principal, ace.rights);
                            gfx.draw_text(&line, Rect::new(body_r.x + 12.0, ly, body_r.w - 24.0, row_h), FontKey::Mono11, pal.text_secondary, TextAlign::Left);
                        }
                        ly += row_h;
                    }
                    gfx.pop_clip();
                    draw_scrollbar_interactive(app, gfx, body_r, total_h, *scroll_y, Some(ScrollTarget::PermissionsModal), pal);
                }
                Err(err) => {
                    gfx.draw_text(err, body_r, FontKey::Ui12, theme::ACCENT_RED, TextAlign::Center);
                }
            }
            let close_r = Rect::new(mr.x + mw - 20.0 - 76.0, mr.y + mh - 44.0, 76.0, 28.0);
            draw_ui_button(app, gfx, close_r, "Close", UiBtnVariant::Primary, true, pal);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);
        }
        ActiveModal::RecycleProperties { stats } => {
            let mw = 400.0f32.min(win.w - 32.0);
            let mh = 200.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Recycle Bin Properties", None, pal);
            let mut y = mr.y + 74.0;
            gfx.draw_text(&format!("Items in Recycle Bin: {}", stats.total_items), Rect::new(mr.x + 20.0, y, mw - 40.0, 22.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
            y += 28.0;
            gfx.draw_text(&format!("Total size: {}", format_size(stats.total_bytes.max(0) as u64)), Rect::new(mr.x + 20.0, y, mw - 40.0, 22.0), FontKey::Ui125, pal.text_secondary, TextAlign::Left);
            let close_r = Rect::new(mr.x + mw - 20.0 - 76.0, mr.y + mh - 44.0, 76.0, 28.0);
            draw_ui_button(app, gfx, close_r, "Close", UiBtnVariant::Primary, true, pal);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);
        }
        ActiveModal::GitInteractiveRebase { onto_sha, entries, selected, scroll_y, .. } => {
            let mw = 580.0f32.min(win.w - 32.0);
            let mh = 430.0f32.min(win.h - 48.0);
            let short = &onto_sha[..onto_sha.len().min(7)];
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Interactive Rebase", Some(&format!("Onto {short}")), pal);
            let body_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mw - 40.0, mh - 126.0);
            gfx.fill_rounded_rect(body_r, 8.0, pal.bg_main);
            gfx.stroke_rounded_rect(body_r, 8.0, pal.border_subtle, 1.0);
            let row_h = 36.0;
            let total_h = entries.len() as f32 * row_h + 8.0;
            *scroll_y = (*scroll_y).clamp(0.0, (total_h - body_r.h).max(0.0));
            gfx.push_clip(body_r.inset(2.0, 2.0));
            let mut ry = body_r.y + 4.0 - *scroll_y;
            for (i, ent) in entries.iter().enumerate() {
                let rr = Rect::new(body_r.x + 6.0, ry, body_r.w - 16.0, row_h - 2.0);
                if rr.y + rr.h >= body_r.y && rr.y <= body_r.y + body_r.h {
                    if *selected == i {
                        gfx.fill_rounded_rect(rr, 5.0, pal.bg_selected);
                    }
                    let act_lbl = ent.action.as_str();
                    let act_r = Rect::new(rr.x + 6.0, rr.y + 5.0, 66.0, 24.0);
                    gfx.fill_rounded_rect(act_r, 4.0, pal.bg_hover);
                    gfx.draw_text(act_lbl, act_r, FontKey::Mono11, theme::ACCENT_CYAN, TextAlign::Center);
                    push_hit(app, act_r, HitAction::GitRebaseCycleAction(i), CursorKind::Pointer, Some("Cycle rebase action"));

                    let txt = format!("{}  {}", &ent.sha[..ent.sha.len().min(7)], ent.summary);
                    gfx.draw_text(&txt, Rect::new(act_r.x + 74.0, rr.y, (rr.w - 140.0).max(40.0), rr.h), FontKey::Ui12, pal.text_primary, TextAlign::Left);
                    push_hit(app, Rect::new(act_r.x + 74.0, rr.y, (rr.w - 140.0).max(40.0), rr.h), HitAction::GitRebaseSelect(i), CursorKind::Pointer, None);

                    let up_r = Rect::new(rr.x + rr.w - 50.0, rr.y + 5.0, 22.0, 24.0);
                    let dn_r = Rect::new(rr.x + rr.w - 25.0, rr.y + 5.0, 22.0, 24.0);
                    gfx.draw_text(theme::icons::ARROW_UP, up_r, FontKey::Icon10, pal.text_secondary, TextAlign::Center);
                    gfx.draw_text(theme::icons::CHEVRON_DOWN, dn_r, FontKey::Icon10, pal.text_secondary, TextAlign::Center);
                    push_hit(app, up_r, HitAction::GitRebaseMoveUp(i), CursorKind::Pointer, Some("Move commit earlier"));
                    push_hit(app, dn_r, HitAction::GitRebaseMoveDown(i), CursorKind::Pointer, Some("Move commit later"));
                }
                ry += row_h;
            }
            gfx.pop_clip();
            draw_scrollbar_interactive(app, gfx, body_r, total_h, *scroll_y, Some(ScrollTarget::GitRebaseModal), pal);
            let ok_r = Rect::new(mr.x + mw - 20.0 - 110.0, mr.y + mh - 46.0, 110.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 68.0, ok_r.y, 68.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Start Rebase", UiBtnVariant::Primary, true, pal);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::GitRebaseSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::GitAskpass { prompt, input, .. } => {
            let mw = 420.0f32.min(win.w - 32.0);
            let mh = 186.0;
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Git Authentication", Some(prompt.as_str()), pal);
            let box_r = Rect::new(mr.x + 20.0, mr.y + 74.0, mw - 40.0, 32.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            input.draw(gfx, box_r.inset(10.0, 0.0), FontKey::Mono12, pal);
            let ok_r = Rect::new(mr.x + mw - 20.0 - 82.0, mr.y + mh - 46.0, 82.0, 28.0);
            let cancel_r = Rect::new(ok_r.x - 8.0 - 68.0, ok_r.y, 68.0, 28.0);
            draw_ui_button(app, gfx, cancel_r, "Cancel", UiBtnVariant::Secondary, true, pal);
            draw_ui_button(app, gfx, ok_r, "Submit", UiBtnVariant::Primary, true, pal);
            push_hit(app, cancel_r, HitAction::GitAskpassCancel, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::GitAskpassSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::GitBlame { path, lines, scroll_y, target_scroll_y, max_scroll } => {
            let mw = 680.0f32.min(win.w - 32.0);
            let mh = 480.0f32.min(win.h - 48.0);
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Git Blame", Some(&path.to_string_lossy()), pal);
            let body_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mw - 40.0, mh - 124.0);
            gfx.fill_rounded_rect(body_r, 8.0, pal.bg_main);
            gfx.stroke_rounded_rect(body_r, 8.0, pal.border_subtle, 1.0);
            match lines {
                Ok(bls) => {
                    let row_h = 18.0;
                    let total_h = bls.len().max(1) as f32 * row_h + 12.0;
                    let msc = (total_h - body_r.h).max(0.0);
                    *max_scroll = msc;
                    *scroll_y = (*scroll_y).clamp(0.0, msc);
                    *target_scroll_y = (*target_scroll_y).clamp(0.0, msc);
                    gfx.push_clip(body_r.inset(4.0, 4.0));
                    let mut ly = body_r.y + 6.0 - *scroll_y;
                    for b in bls.iter() {
                        if ly + row_h >= body_r.y && ly <= body_r.y + body_r.h {
                            let meta = format!("{:>4} {} {}", b.line_no, b.short_sha, b.author);
                            gfx.draw_text(&meta, Rect::new(body_r.x + 8.0, ly, 168.0, row_h), FontKey::Mono11, theme::ACCENT_CYAN, TextAlign::Left);
                            gfx.draw_text(&b.text, Rect::new(body_r.x + 180.0, ly, (body_r.w - 192.0).max(40.0), row_h), FontKey::Mono11, pal.text_secondary, TextAlign::Left);
                        }
                        ly += row_h;
                    }
                    gfx.pop_clip();
                    draw_scrollbar_interactive(app, gfx, body_r, total_h, *scroll_y, Some(ScrollTarget::GitBlameModal), pal);
                }
                Err(err) => {
                    gfx.draw_text(err, body_r, FontKey::Ui12, pal.text_muted, TextAlign::Center);
                }
            }
            let close_r = Rect::new(mr.x + mw - 20.0 - 76.0, mr.y + mh - 44.0, 76.0, 28.0);
            draw_ui_button(app, gfx, close_r, "Close", UiBtnVariant::Primary, true, pal);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);
        }
        ActiveModal::Submodules { items, scroll_y, .. } => {
            let mw = 520.0f32.min(win.w - 32.0);
            let mh = 360.0f32.min(win.h - 48.0);
            let mr = draw_modal_shell(app, gfx, win, mw, mh, "Git Submodules", None, pal);
            let body_r = Rect::new(mr.x + 20.0, mr.y + 68.0, mw - 40.0, mh - 124.0);
            gfx.fill_rounded_rect(body_r, 8.0, pal.bg_main);
            gfx.stroke_rounded_rect(body_r, 8.0, pal.border_subtle, 1.0);
            let row_h = 44.0;
            let total_h = items.len() as f32 * row_h + 8.0;
            *scroll_y = (*scroll_y).clamp(0.0, (total_h - body_r.h).max(0.0));
            if items.is_empty() {
                gfx.draw_text("No submodules configured in repository", body_r, FontKey::Ui12, pal.text_dim, TextAlign::Center);
            } else {
                gfx.push_clip(body_r.inset(2.0, 2.0));
                let mut ry = body_r.y + 4.0 - *scroll_y;
                for sm in items.iter() {
                    let rr = Rect::new(body_r.x + 8.0, ry, body_r.w - 20.0, row_h - 4.0);
                    if rr.y + rr.h >= body_r.y && rr.y <= body_r.y + body_r.h {
                        gfx.draw_text(&sm.path, Rect::new(rr.x + 4.0, rr.y + 2.0, rr.w - 92.0, 18.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                        let sub_txt = format!("{} · {}", &sm.sha[..sm.sha.len().min(7)], sm.description);
                        gfx.draw_text(&sub_txt, Rect::new(rr.x + 4.0, rr.y + 20.0, rr.w - 92.0, 16.0), FontKey::Mono11, pal.text_muted, TextAlign::Left);
                        let up_r = Rect::new(rr.x + rr.w - 82.0, rr.y + 6.0, 78.0, 26.0);
                        draw_ui_button(app, gfx, up_r, "Update", UiBtnVariant::Secondary, true, pal);
                        push_hit(app, up_r, HitAction::GitSubmoduleUpdate(sm.path.clone()), CursorKind::Pointer, Some("git submodule update --init"));
                    }
                    ry += row_h;
                }
                gfx.pop_clip();
                draw_scrollbar_interactive(app, gfx, body_r, total_h, *scroll_y, Some(ScrollTarget::SubmodulesModal), pal);
            }
            let close_r = Rect::new(mr.x + mw - 20.0 - 76.0, mr.y + mh - 44.0, 76.0, 28.0);
            draw_ui_button(app, gfx, close_r, "Close", UiBtnVariant::Primary, true, pal);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);
        }
    }

    app.active_modal = Some(modal);
}

#[derive(Clone)]
pub struct BatchPreview {
    pub highlighted: String,
    pub suffix: String,
    pub full_name: String,
    pub changed: bool,
    pub has_conflict: bool,
}

fn split_stem_and_ext(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    }
}

pub fn compute_batch_preview(target: &BatchTarget, idx: usize, br: &BatchRenameState) -> BatchPreview {
    let (orig_stem, orig_ext) = split_stem_and_ext(&target.orig_name, target.is_dir);
    let base_stem = if br.preserve_ext { orig_stem } else { target.orig_name.as_str() };
    let pad_w = if br.pad_width > 0 {
        br.pad_width
    } else {
        br.targets.len().to_string().len().max(2)
    };
    let seq_num = br.start_num + idx * br.step_num.max(1);

    let new_hl = if br.pattern_mode {
        let pat = br.pattern_input.text.as_str();
        if pat.is_empty() {
            base_stem.to_string()
        } else {
            let (yy, mm, dd, hh, min, sec) = crate::fs::format_local_date_parts(target.modified_unix);
            let num_str = format!("{seq_num:0width$}", width = pad_w);
            let date_str = format!("{yy:04}-{mm:02}-{dd:02}");
            let time_str = format!("{hh:02}-{min:02}-{sec:02}");
            let ext_plain = orig_ext.strip_prefix('.').unwrap_or("");
            pat.replace("{n}", &num_str)
                .replace("{i}", &num_str)
                .replace("{index}", &num_str)
                .replace("{id}", &target.unique_id)
                .replace("{date}", &date_str)
                .replace("{year}", &format!("{yy:04}"))
                .replace("{month}", &format!("{mm:02}"))
                .replace("{day}", &format!("{dd:02}"))
                .replace("{time}", &time_str)
                .replace("{name}", base_stem)
                .replace("{ext}", ext_plain)
        }
    } else {
        let find = br.find_input.text.as_str();
        let repl = br.replace_input.text.as_str();
        let mut s = if find.is_empty() {
            base_stem.to_string()
        } else if br.use_regex {
            if let Ok(re) = crate::fs::search::SimpleRegex::compile(find) {
                re.replace_all(base_stem, repl)
            } else {
                base_stem.to_string()
            }
        } else if br.ignore_case {
            replace_case_insensitive(base_stem, find, repl)
        } else {
            base_stem.replace(find, repl)
        };
        if br.sequential {
            s = format!("{s}_{seq_num:0width$}", width = pad_w);
        }
        s
    };

    let new_hl = apply_case_mode(&new_hl, br.case_mode);
    let suffix = if br.preserve_ext { orig_ext.to_string() } else { String::new() };
    let full_name = format!("{new_hl}{suffix}");
    let changed = full_name != target.orig_name;
    BatchPreview {
        highlighted: new_hl,
        suffix,
        full_name,
        changed,
        has_conflict: false,
    }
}

fn apply_case_mode(s: &str, mode: BatchCaseMode) -> String {
    match mode {
        BatchCaseMode::AsIs => s.to_string(),
        BatchCaseMode::Lower => s.to_lowercase(),
        BatchCaseMode::Upper => s.to_uppercase(),
        BatchCaseMode::Title => {
            let mut out = String::with_capacity(s.len());
            let mut cap_next = true;
            for ch in s.chars() {
                if ch.is_alphanumeric() {
                    if cap_next {
                        for uc in ch.to_uppercase() {
                            out.push(uc);
                        }
                        cap_next = false;
                    } else {
                        for lc in ch.to_lowercase() {
                            out.push(lc);
                        }
                    }
                } else {
                    out.push(ch);
                    cap_next = ch == ' ' || ch == '_' || ch == '-' || ch == '.';
                }
            }
            out
        }
    }
}

fn replace_case_insensitive(haystack: &str, needle: &str, repl: &str) -> String {
    let lower_h = haystack.to_ascii_lowercase();
    let lower_n = needle.to_ascii_lowercase();
    if lower_n.is_empty() {
        return haystack.to_string();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(found) = lower_h[pos..].find(&lower_n) {
        let abs = pos + found;
        out.push_str(&haystack[pos..abs]);
        out.push_str(repl);
        pos = abs + lower_n.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

fn batch_preview_for_path(app: &VelumApp, pane_idx: usize, path: &PathBuf) -> Option<BatchPreview> {
    let br = app.batch_rename.as_ref()?;
    if br.pane_id != pane_idx {
        return None;
    }
    app.batch_previews.get(path).cloned()
}

fn find_search_match_spans(label: &str, query: &str) -> Vec<(usize, usize)> {
    let lower_label = label.to_ascii_lowercase();
    let mut raw_spans: Vec<(usize, usize)> = Vec::new();
    for token in query.split_whitespace() {
        let bare = token.trim_matches('"');
        if bare.contains(':') {
            continue;
        }
        for part in bare.split(['*', '?']).filter(|s| !s.is_empty()) {
            let needle = part.to_ascii_lowercase();
            if let Some(pos) = lower_label.find(&needle) {
                raw_spans.push((pos, pos + needle.len()));
            }
        }
    }
    if raw_spans.is_empty() {
        return raw_spans;
    }
    raw_spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(raw_spans.len());
    for (s, e) in raw_spans {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }
    merged
}

fn draw_text_highlighted(
    gfx: &Renderer,
    label: &str,
    query: &str,
    rect: Rect,
    font: FontKey,
    text_color: Color,
    align: TextAlign,
    accent: Color,
    is_dark: bool,
) {
    let spans = find_search_match_spans(label, query);
    if spans.is_empty() {
        gfx.draw_text(label, rect, font, text_color, align);
        return;
    }
    if let Some(layout) = gfx.create_single_line_layout(label, font) {
        let total_w = gfx.measure_text(label, font);
        let base_x = match align {
            TextAlign::Left => rect.x,
            TextAlign::Center => rect.x + ((rect.w - total_w) * 0.5).max(0.0),
            TextAlign::Right => rect.x + (rect.w - total_w).max(0.0),
        };
        let pill_h = (rect.h - 11.0).clamp(15.0, 19.0);
        let pill_y = rect.y + (rect.h - pill_h) * 0.5;
        let fill_col = accent.with_alpha(if is_dark { 0.24 } else { 0.20 });
        let border_col = accent.with_alpha(if is_dark { 0.50 } else { 0.45 });
        gfx.push_clip(rect.inset(-2.0, 0.0));
        for (byte_s, byte_e) in spans {
            let u16_s = label[..byte_s].encode_utf16().count() as u32;
            let u16_e = label[..byte_e].encode_utf16().count() as u32;
            let x0 = base_x + Renderer::caret_x_in_layout(&layout, u16_s);
            let x1 = base_x + Renderer::caret_x_in_layout(&layout, u16_e);
            if x1 > x0 + 0.5 {
                let pr = Rect::new(x0 - 0.5, pill_y, (x1 - x0) + 1.0, pill_h);
                gfx.fill_rounded_rect(pr, 3.0, fill_col);
                gfx.stroke_rounded_rect(pr, 3.0, border_col, 1.0);
            }
        }
        gfx.pop_clip();
    }
    gfx.draw_text(label, rect, font, text_color, align);
}

fn draw_inline_rename_box(
    gfx: &Renderer,
    box_r: Rect,
    text_r: Rect,
    font: FontKey,
    ir: &mut InlineRenameState,
    pal: &Palette,
) {
    gfx.fill_rounded_rect(box_r, 4.0, pal.bg_input_focus);
    gfx.stroke_rounded_rect(box_r, 4.0, pal.border_focus, 1.0);
    ir.input.draw(gfx, text_r, font, pal);
}

fn draw_inline_batch_preview(
    gfx: &Renderer,
    rect: Rect,
    font: FontKey,
    prev: &BatchPreview,
    center: bool,
    pal: &Palette,
) {
    let suf_w = if prev.suffix.is_empty() { 0.0 } else { gfx.measure_text(&prev.suffix, font) };
    let pad_x = 4.0;
    let max_hl_w = (rect.w - suf_w - pad_x * 2.0 - 2.0).max(20.0);
    let hl_w = gfx.measure_text(&prev.highlighted, font).min(max_hl_w);
    let pill_w = hl_w + pad_x * 2.0;
    let total_w = (pill_w + suf_w).min(rect.w);

    let start_x = if center {
        rect.x + ((rect.w - total_w) * 0.5).max(0.0)
    } else {
        rect.x - pad_x
    };
    let pill_h = (rect.h - 6.0).clamp(16.0, 20.0);
    let pill_y = rect.y + (rect.h - pill_h) * 0.5;
    let pill_r = Rect::new(start_x, pill_y, pill_w, pill_h);

    let fill_col = if prev.has_conflict {
        theme::ACCENT_RED_BG
    } else if pal.is_dark {
        Color::rgba(0x02, 0x84, 0xc7, 0.36)
    } else {
        Color::rgba(0x02, 0x84, 0xc7, 0.16)
    };

    gfx.fill_rounded_rect(pill_r, 3.5, fill_col);
    if prev.has_conflict {
        gfx.stroke_rounded_rect(pill_r, 3.5, theme::ACCENT_RED.with_alpha(0.75), 1.0);
    }
    gfx.draw_text(
        &prev.highlighted,
        Rect::new(pill_r.x + pad_x, rect.y, hl_w, rect.h),
        font,
        pal.text_primary,
        TextAlign::Left,
    );
    if !prev.suffix.is_empty() {
        gfx.draw_text(
            &prev.suffix,
            Rect::new(pill_r.x + pill_r.w + 1.0, rect.y, (rect.x + rect.w - (pill_r.x + pill_r.w + 1.0)).max(8.0), rect.h),
            font,
            pal.text_muted,
            TextAlign::Left,
        );
    }
}

fn draw_batch_rename_hud(app: &mut VelumApp, gfx: &Renderer, area: Rect, pal: &Palette) {
    gfx.fill_rect(area, pal.bg_subtoolbar);
    gfx.draw_line(area.x, area.y + 0.5, area.x + area.w, area.y + 0.5, pal.border_subtle, 1.0);
    push_hit(app, area, HitAction::Noop, CursorKind::Arrow, None);

    let Some(mut br) = app.batch_rename.take() else {
        return;
    };

    let mut has_conflict = false;
    let mut changed_count = 0usize;
    for p in app.batch_previews.values() {
        if p.changed {
            changed_count += 1;
        }
        if p.has_conflict {
            has_conflict = true;
        }
    }

    let pad_x = 16.0;
    let y1 = area.y + 8.0;
    let row_h = 26.0;
    let compact = area.w < 560.0;

    let mut tx = area.x + pad_x;
    for (label, is_pat, tip) in [
        ("Pattern", true, "Rename using pattern tokens ({n}, {id}, {date})"),
        ("Replace", false, "Find and replace text across selected names"),
    ] {
        let tw = gfx.measure_text(label, FontKey::Ui12) + 12.0;
        let tr = Rect::new(tx, y1, tw, row_h);
        let active = br.pattern_mode == is_pat;
        let hov = ui_hovered(app, tr);
        gfx.draw_text(
            label,
            tr,
            if active { FontKey::Ui12Medium } else { FontKey::Ui12 },
            if active { pal.text_primary } else if hov { pal.text_body } else { pal.text_muted },
            TextAlign::Center,
        );
        if active {
            gfx.fill_rounded_rect(
                Rect::new(tr.x + 6.0, tr.y + tr.h - 2.0, tr.w - 12.0, 1.5),
                0.75,
                theme::ACCENT_CYAN,
            );
        }
        push_hit(app, tr, HitAction::BatchRenameMode(is_pat), CursorKind::Pointer, Some(tip));
        tx += tw + 2.0;
    }

    gfx.draw_line(tx + 4.0, y1 + 5.0, tx + 4.0, y1 + row_h - 5.0, pal.border_subtle, 1.0);
    let inp_x = tx + 13.0;

    let cancel_w = 26.0;
    let apply_lbl = if changed_count > 0 {
        format!("Rename {changed_count}")
    } else {
        "Rename".into()
    };
    let apply_w = (gfx.measure_text(&apply_lbl, FontKey::Ui12) + 20.0).max(68.0);
    let cancel_r = Rect::new(area.x + area.w - pad_x - cancel_w, y1, cancel_w, row_h);
    let apply_r = Rect::new(cancel_r.x - 4.0 - apply_w, y1, apply_w, row_h);

    let can_apply = changed_count > 0 && !has_conflict;
    draw_ui_button_view(app, gfx, apply_r, &apply_lbl, UiBtnVariant::Primary, can_apply, pal);
    if can_apply {
        push_hit(app, apply_r, HitAction::BatchRenameApply, CursorKind::Pointer, Some("Apply batch rename (Enter)"));
    }

    let c_hov = ui_hovered(app, cancel_r);
    if c_hov {
        gfx.fill_rounded_rect(cancel_r, 5.0, pal.bg_hover);
    }
    gfx.draw_text(theme::icons::CLOSE, cancel_r, FontKey::Icon12, if c_hov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
    push_hit(app, cancel_r, HitAction::BatchRenameCancel, CursorKind::Pointer, Some("Cancel (Esc)"));

    let inp_w = (apply_r.x - 8.0 - inp_x).max(90.0);
    if br.pattern_mode {
        let box_r = Rect::new(inp_x, y1, inp_w, row_h);
        let foc = app.focus == FocusField::BatchRename && br.pattern_input.focused;
        gfx.fill_rounded_rect(box_r, 5.0, if foc { pal.bg_input_focus } else { pal.bg_input });
        gfx.stroke_rounded_rect(box_r, 5.0, if has_conflict { theme::ACCENT_RED } else if foc { pal.border_focus.with_alpha(0.75) } else { pal.border_subtle }, 1.0);
        br.pattern_input.draw(gfx, box_r.inset(8.0, 0.0), FontKey::Mono12, pal);
        push_hit(app, box_r, HitAction::BatchRenameField(0), CursorKind::Text, None);
    } else {
        let half = ((inp_w - 6.0) * 0.5).max(40.0);
        let f_r = Rect::new(inp_x, y1, half, row_h);
        let r_r = Rect::new(inp_x + half + 6.0, y1, half, row_h);
        let f_foc = app.focus == FocusField::BatchRename && br.active_field == 0;
        let r_foc = app.focus == FocusField::BatchRename && br.active_field == 1;
        gfx.fill_rounded_rect(f_r, 5.0, if f_foc { pal.bg_input_focus } else { pal.bg_input });
        gfx.stroke_rounded_rect(f_r, 5.0, if f_foc { pal.border_focus.with_alpha(0.75) } else { pal.border_subtle }, 1.0);
        br.find_input.draw(gfx, f_r.inset(8.0, 0.0), FontKey::Mono12, pal);
        push_hit(app, f_r, HitAction::BatchRenameField(0), CursorKind::Text, None);

        gfx.fill_rounded_rect(r_r, 5.0, if r_foc { pal.bg_input_focus } else { pal.bg_input });
        gfx.stroke_rounded_rect(r_r, 5.0, if r_foc { pal.border_focus.with_alpha(0.75) } else { pal.border_subtle }, 1.0);
        br.replace_input.draw(gfx, r_r.inset(8.0, 0.0), FontKey::Mono12, pal);
        push_hit(app, r_r, HitAction::BatchRenameField(1), CursorKind::Text, None);
    }

    let mut cx = area.x + pad_x;
    let y2 = area.y + 40.0;
    let chip_h = 22.0;

    let draw_ghost = |app: &mut VelumApp, label: &str, active: bool, x: &mut f32, y: f32, action: HitAction, tip: &'static str| {
        let w = gfx.measure_text(label, FontKey::Ui11) + 14.0;
        if *x + w > area.x + area.w - pad_x {
            return false;
        }
        let r = Rect::new(*x, y, w, chip_h);
        let hov = ui_hovered(app, r);
        if hov {
            gfx.fill_rounded_rect(r, 4.0, pal.bg_hover);
        }
        let col = if active {
            theme::ACCENT_CYAN
        } else if hov {
            pal.text_primary
        } else {
            pal.text_muted
        };
        gfx.draw_text(label, r, FontKey::Ui11, col, TextAlign::Center);
        push_hit(app, r, action, CursorKind::Pointer, Some(tip));
        *x += w + 2.0;
        true
    };

    if br.pattern_mode {
        draw_ghost(app, "+ Number", br.pattern_input.text.contains("{n}"), &mut cx, y2, HitAction::BatchRenameInsertToken("{n}"), "Insert zero-padded index ({n})");
        let has_id = br.pattern_input.text.contains("{id}");
        draw_ghost(app, "+ Unique ID", has_id, &mut cx, y2, HitAction::BatchRenameInsertToken("{id}"), "Insert unique random ID ({id})");
        if has_id && cx + 24.0 < area.x + area.w - pad_x {
            let rr = Rect::new(cx, y2, 22.0, chip_h);
            let rhov = ui_hovered(app, rr);
            if rhov {
                gfx.fill_rounded_rect(rr, 4.0, pal.bg_hover);
            }
            gfx.draw_text(theme::icons::REFRESH, rr, FontKey::Icon10, if rhov { pal.text_primary } else { theme::ACCENT_CYAN }, TextAlign::Center);
            push_hit(app, rr, HitAction::BatchRenameRegenIds, CursorKind::Pointer, Some("Regenerate unique IDs"));
            cx += 24.0;
        }
        draw_ghost(app, "+ File Date", br.pattern_input.text.contains("{date}"), &mut cx, y2, HitAction::BatchRenameInsertToken("{date}"), "Insert file modified date YYYY-MM-DD ({date})");
        draw_ghost(app, "+ Original", br.pattern_input.text.contains("{name}"), &mut cx, y2, HitAction::BatchRenameInsertToken("{name}"), "Insert original stem ({name})");
    } else {
        draw_ghost(app, "Match case", !br.ignore_case, &mut cx, y2, HitAction::BatchRenameToggleCase, "Case-sensitive matching");
        draw_ghost(app, "+ Number", br.sequential, &mut cx, y2, HitAction::BatchRenameToggleSeq, "Append sequential index (_01, _02)");
    }

    let right_y = if compact { area.y + 66.0 } else { y2 };
    let case_lbl = br.case_mode.label();
    let case_active = br.case_mode != BatchCaseMode::AsIs;
    let ext_lbl = if br.preserve_ext { "✓ Preserve .ext" } else { "Edit .ext" };
    let status_txt = if has_conflict {
        "Duplicate name".to_string()
    } else {
        format!("{} items", br.targets.len())
    };

    if compact {
        let mut rcx = area.x + pad_x;
        draw_ghost(app, case_lbl, case_active, &mut rcx, right_y, HitAction::BatchRenameCycleCase, "Cycle casing: Original / lowercase / UPPERCASE / Title Case");
        draw_ghost(app, ext_lbl, br.preserve_ext, &mut rcx, right_y, HitAction::BatchRenameToggleExt, "Toggle preserving file extensions");
    } else {
        let mut rx = area.x + area.w - pad_x;
        let ext_w = gfx.measure_text(ext_lbl, FontKey::Ui11) + 12.0;
        let case_w = gfx.measure_text(case_lbl, FontKey::Ui11) + 12.0;
        let st_w = gfx.measure_text(&status_txt, FontKey::Ui11) + 6.0;

        if rx - ext_w - case_w - st_w - 16.0 > cx {
            let ext_r = Rect::new(rx - ext_w, right_y, ext_w, chip_h);
            let ehov = ui_hovered(app, ext_r);
            if ehov {
                gfx.fill_rounded_rect(ext_r, 4.0, pal.bg_hover);
            }
            gfx.draw_text(ext_lbl, ext_r, FontKey::Ui11, if br.preserve_ext { pal.text_body } else { pal.text_dim }, TextAlign::Center);
            push_hit(app, ext_r, HitAction::BatchRenameToggleExt, CursorKind::Pointer, Some("Edit stem only and preserve file extensions"));
            rx -= ext_w + 4.0;

            let case_r = Rect::new(rx - case_w, right_y, case_w, chip_h);
            let chov = ui_hovered(app, case_r);
            if chov {
                gfx.fill_rounded_rect(case_r, 4.0, pal.bg_hover);
            }
            gfx.draw_text(case_lbl, case_r, FontKey::Ui11, if case_active { theme::ACCENT_CYAN } else if chov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
            push_hit(app, case_r, HitAction::BatchRenameCycleCase, CursorKind::Pointer, Some("Cycle casing: Original / lowercase / UPPERCASE / Title Case"));
            rx -= case_w + 10.0;

            gfx.draw_text(
                &status_txt,
                Rect::new(rx - st_w, right_y, st_w, chip_h),
                FontKey::Ui11,
                if has_conflict { theme::ACCENT_RED } else { pal.text_dim },
                TextAlign::Right,
            );
        }
    }

    app.batch_rename = Some(br);
}

fn wrap_toast_lines(gfx: &Renderer, msg: &str, max_w: f32, max_lines: usize) -> (Vec<String>, bool) {
    let mut lines: Vec<String> = Vec::new();
    let mut truncated = false;

    for raw_para in msg.replace('\r', "").split('\n') {
        let trimmed_para = raw_para.trim();
        if trimmed_para.is_empty() {
            continue;
        }
        let mut cur = String::new();
        for word in trimmed_para.split_whitespace() {
            let candidate = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if gfx.measure_text(&candidate, FontKey::Ui12Medium) <= max_w {
                cur = candidate;
            } else if !cur.is_empty() {
                lines.push(cur);
                cur = String::new();
                if lines.len() >= max_lines {
                    truncated = true;
                    break;
                }
                if gfx.measure_text(word, FontKey::Ui12Medium) <= max_w {
                    cur = word.to_string();
                } else {
                    let mut clip_w = String::new();
                    for ch in word.chars() {
                        clip_w.push(ch);
                        if gfx.measure_text(&clip_w, FontKey::Ui12Medium) > max_w - 10.0 {
                            clip_w.pop();
                            break;
                        }
                    }
                    clip_w.push('…');
                    lines.push(clip_w);
                    truncated = true;
                    if lines.len() >= max_lines {
                        break;
                    }
                }
            } else {
                let mut clip_w = String::new();
                for ch in word.chars() {
                    clip_w.push(ch);
                    if gfx.measure_text(&clip_w, FontKey::Ui12Medium) > max_w - 10.0 {
                        clip_w.pop();
                        break;
                    }
                }
                clip_w.push('…');
                lines.push(clip_w);
                truncated = true;
                if lines.len() >= max_lines {
                    break;
                }
            }
        }
        if truncated && lines.len() >= max_lines {
            break;
        }
        if !cur.is_empty() {
            if lines.len() >= max_lines {
                truncated = true;
                break;
            }
            lines.push(cur);
        }
    }

    if lines.is_empty() {
        lines.push(msg.trim().to_string());
    }
    if truncated {
        if let Some(last) = lines.last_mut() {
            if !last.ends_with('…') {
                while !last.is_empty() && gfx.measure_text(&format!("{last}…"), FontKey::Ui12Medium) > max_w {
                    last.pop();
                }
                last.push('…');
            }
        }
    }
    (lines, truncated)
}

fn draw_transfer_pause_glyph(gfx: &Renderer, r: Rect, paused: bool, col: Color) {
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    if paused {
        let pts = [
            (cx - 3.2, cy - 4.4),
            (cx + 4.4, cy),
            (cx - 3.2, cy + 4.4),
        ];
        gfx.fill_polygon(&pts, col);
    } else {
        let bar_w = 2.0;
        let bar_h = 9.0;
        let gap = 2.6;
        let y = (cy - bar_h * 0.5).round();
        gfx.fill_rounded_rect(Rect::new((cx - gap * 0.5 - bar_w).round(), y, bar_w, bar_h), 0.9, col);
        gfx.fill_rounded_rect(Rect::new((cx + gap * 0.5).round(), y, bar_w, bar_h), 0.9, col);
    }
}

fn fmt_transfer_speed(bps: f64) -> String {
    if bps >= 1_073_741_824.0 {
        format!("{:.2} GB/s", bps / 1_073_741_824.0)
    } else if bps >= 1_048_576.0 {
        format!("{:.1} MB/s", bps / 1_048_576.0)
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else if bps > 0.0 {
        format!("{:.0} B/s", bps)
    } else {
        "0 KB/s".into()
    }
}

fn draw_transfer_hud(
    app: &mut VelumApp,
    gfx: &Renderer,
    workspace: Rect,
    win: Rect,
    pal: &Palette,
) {
    let Some(snap) = app.transfer_active.clone() else {
        app.transfer_hud_rect = Default::default();
        return;
    };
    let u = app.transfer_hud_expand_t.clamp(0.0, 1.0);
    let ease = u * u * (3.0 - 2.0 * u);

    let compact_w = 368.0f32.min((workspace.w - 32.0).max(220.0));
    let compact_h = 68.0;
    let expanded_w = 408.0f32.min((workspace.w - 32.0).max(250.0));
    let bottom_margin = if app.settings.show_status_bar { 40.0 } else { 14.0 };
    let expanded_h = 248.0f32.min((win.h - bottom_margin - 52.0).max(168.0));

    let card_w = compact_w + (expanded_w - compact_w) * ease;
    let card_h = compact_h + (expanded_h - compact_h) * ease;
    let cx = (workspace.x + workspace.w - card_w - 16.0).max(12.0);
    let cy = (win.h - bottom_margin - card_h).max(48.0);
    let card = Rect::new(cx, cy, card_w, card_h);
    app.transfer_hud_rect = card;

    gfx.fill_rounded_rect(
        Rect::new(card.x, card.y + 3.0, card.w, card.h),
        10.0,
        pal.shadow.with_alpha(if pal.is_dark { 0.38 } else { 0.14 }),
    );
    gfx.fill_rounded_rect(card, 10.0, pal.bg_menu);
    gfx.stroke_rounded_rect(card, 10.0, pal.border_menu, 1.0);
    push_hit(
        app,
        card,
        HitAction::TransferToggleExpand,
        CursorKind::Pointer,
        Some(if app.transfer_hud_expanded { "Fewer details" } else { "More details" }),
    );

    let btn_sz = 22.0;
    let cancel_r = Rect::new(card.x + card.w - 10.0 - btn_sz, card.y + 8.0, btn_sz, btn_sz);
    let pause_r = Rect::new(cancel_r.x - 4.0 - btn_sz, card.y + 8.0, btn_sz, btn_sz);
    let expand_r = Rect::new(pause_r.x - 4.0 - btn_sz, card.y + 8.0, btn_sz, btn_sz);

    let c_hov = hud_hovered(app, cancel_r);
    let c_press = hud_pressed(app, cancel_r);
    if let Some(bg) = interactive_bg(c_hov, c_press, false, true, pal) {
        gfx.fill_rounded_rect(cancel_r, 5.0, bg);
    }
    gfx.draw_text(
        theme::icons::CLOSE,
        cancel_r,
        FontKey::Icon10,
        if c_hov || c_press { theme::ACCENT_RED } else { pal.text_muted },
        TextAlign::Center,
    );
    push_hit(app, cancel_r, HitAction::TransferCancel, CursorKind::Pointer, Some("Cancel transfer"));

    let p_hov = hud_hovered(app, pause_r);
    let p_press = hud_pressed(app, pause_r);
    if let Some(bg) = interactive_bg(p_hov, p_press, snap.paused, false, pal) {
        gfx.fill_rounded_rect(pause_r, 5.0, bg);
    }
    draw_transfer_pause_glyph(
        gfx,
        pause_r,
        snap.paused,
        if snap.paused || p_hov { pal.text_primary } else { pal.text_secondary },
    );
    push_hit(
        app,
        pause_r,
        HitAction::TransferTogglePause,
        CursorKind::Pointer,
        Some(if snap.paused { "Resume transfer" } else { "Pause transfer" }),
    );

    let e_hov = hud_hovered(app, expand_r);
    let e_press = hud_pressed(app, expand_r);
    if let Some(bg) = interactive_bg(e_hov, e_press, app.transfer_hud_expanded, false, pal) {
        gfx.fill_rounded_rect(expand_r, 5.0, bg);
    }
    gfx.draw_text(
        if app.transfer_hud_expanded { theme::icons::CHEVRON_DOWN } else { theme::icons::CHEVRON_UP },
        expand_r,
        FontKey::Icon10,
        if e_hov || app.transfer_hud_expanded { pal.text_primary } else { pal.text_muted },
        TextAlign::Center,
    );
    push_hit(
        app,
        expand_r,
        HitAction::TransferToggleExpand,
        CursorKind::Pointer,
        Some(if app.transfer_hud_expanded { "Fewer details" } else { "More details" }),
    );

    let kind_icon = match snap.kind {
        crate::fs::transfer::TransferKind::Copy | crate::fs::transfer::TransferKind::Duplicate => theme::icons::COPY,
        crate::fs::transfer::TransferKind::Move => theme::icons::CUT,
        crate::fs::transfer::TransferKind::DeleteRecycle | crate::fs::transfer::TransferKind::DeletePermanent => theme::icons::TRASH,
        crate::fs::transfer::TransferKind::Compress | crate::fs::transfer::TransferKind::Extract => theme::icons::ARCHIVE,
    };
    let ratio = if snap.total_bytes > 0 {
        (snap.completed_bytes as f64 / snap.total_bytes as f64).clamp(0.0, 1.0) as f32
    } else if snap.total_items > 0 {
        (snap.completed_items as f64 / snap.total_items as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let accent = if snap.paused { theme::ACCENT_AMBER } else { theme::ACCENT_CYAN };

    let title_x = card.x + 12.0;
    let title_w = (expand_r.x - title_x - 8.0).max(80.0);
    let title = if app.transfer_queued > 0 {
        format!("{} (+{} queued)", snap.label, app.transfer_queued)
    } else {
        snap.label.clone()
    };

    gfx.push_clip(card);
    if ease < 0.25 {
        gfx.draw_text(&title, Rect::new(title_x, card.y + 8.0, title_w, 18.0), FontKey::Ui12Medium, pal.text_primary, TextAlign::Left);
        let sub = {
            let count_txt = if snap.total_bytes > 0 {
                if snap.total_items <= 1 {
                    format!("{} / {}", format_size(snap.completed_bytes), format_size(snap.total_bytes))
                } else {
                    format!(
                        "{} / {} ({}/{})",
                        format_size(snap.completed_bytes),
                        format_size(snap.total_bytes),
                        snap.completed_items,
                        snap.total_items
                    )
                }
            } else if snap.total_items > 0 {
                let unit = if snap.total_items == 1 { "item" } else { "items" };
                format!("{} / {} {unit}", snap.completed_items, snap.total_items)
            } else {
                let unit = if snap.completed_items == 1 { "item" } else { "items" };
                format!("{} {unit}", snap.completed_items)
            };
            if snap.paused {
                format!("Paused · {count_txt}")
            } else {
                let speed_txt = if snap.bytes_per_sec >= 1024.0 {
                    fmt_transfer_speed(snap.bytes_per_sec)
                } else {
                    String::new()
                };
                let eta_txt = snap
                    .eta_secs
                    .map(|s| format!("{} left", crate::fs::format_eta_secs(s)))
                    .unwrap_or_default();
                let mut parts = vec![count_txt];
                if !speed_txt.is_empty() {
                    parts.push(speed_txt);
                }
                if !eta_txt.is_empty() {
                    parts.push(eta_txt);
                }
                if !snap.current_item.is_empty() && parts.len() < 4 {
                    parts.push(snap.current_item.clone());
                }
                parts.join(" · ")
            }
        };
        gfx.draw_text(&sub, Rect::new(title_x, card.y + 28.0, card.w - 24.0, 15.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
    } else {
        let da = ((ease - 0.15) / 0.85).clamp(0.0, 1.0);
        gfx.draw_text(
            kind_icon,
            Rect::new(title_x, card.y + 10.0, 16.0, 18.0),
            FontKey::Icon12,
            accent.with_alpha(da),
            TextAlign::Left,
        );
        gfx.draw_text(
            &title,
            Rect::new(title_x + 20.0, card.y + 9.0, (title_w - 20.0).max(60.0), 20.0),
            FontKey::Ui125Semi,
            pal.text_primary.with_alpha(da),
            TextAlign::Left,
        );

        let pct_txt = format!("{}% complete", (ratio * 100.0).round() as u32);
        let route_txt = if !snap.source_label.is_empty() && !snap.dest_label.is_empty() {
            format!("From {} to {}", snap.source_label, snap.dest_label)
        } else if !snap.source_label.is_empty() {
            format!("In {}", snap.source_label)
        } else {
            String::new()
        };
        let route_w = (card.w - 124.0).max(80.0);
        gfx.draw_text(
            &route_txt,
            Rect::new(title_x, card.y + 30.0, route_w, 16.0),
            FontKey::Ui11,
            pal.text_muted.with_alpha(da),
            TextAlign::Left,
        );
        gfx.draw_text(
            &pct_txt,
            Rect::new(card.x + card.w - 108.0, card.y + 30.0, 96.0, 16.0),
            FontKey::Ui115,
            accent.with_alpha(da),
            TextAlign::Right,
        );

        let graph_h = (card.h - 128.0).clamp(48.0, 114.0);
        let graph_r = Rect::new(title_x, card.y + 52.0, card.w - 24.0, graph_h);
        let graph_bg = if pal.is_dark {
            Color::rgba(255, 255, 255, 0.032 * da)
        } else {
            Color::rgba(0, 0, 0, 0.025 * da)
        };
        gfx.fill_rounded_rect(graph_r, 6.0, graph_bg);
        gfx.stroke_rounded_rect(graph_r, 6.0, pal.border_subtle.with_alpha(pal.border_subtle.a * da), 1.0);

        let grid_col = pal.border_row.with_alpha(pal.border_row.a * da);
        for frac in [0.25_f32, 0.5, 0.75] {
            let gy = graph_r.y + graph_r.h * frac;
            gfx.draw_line(graph_r.x + 1.0, gy, graph_r.x + graph_r.w - 1.0, gy, grid_col, 1.0);
            let gx = graph_r.x + graph_r.w * frac;
            gfx.draw_line(gx, graph_r.y + 1.0, gx, graph_r.y + graph_r.h - 1.0, grid_col, 1.0);
        }

        let plot = Rect::new(graph_r.x + 2.0, graph_r.y + 18.0, (graph_r.w - 4.0).max(20.0), (graph_r.h - 22.0).max(16.0));
        gfx.push_clip(graph_r.inset(1.0, 1.0));
        if snap.total_bytes > 0 && app.transfer_speed_history.len() >= 2 {
            let scale_top = app.transfer_peak_bps.max(65_536.0) * 1.15;
            let hist_len = app.transfer_speed_history.len();
            let slots = 60usize;
            let start_slot = slots.saturating_sub(hist_len);
            let mut raw_pts = Vec::with_capacity(hist_len);
            for (i, &bps) in app.transfer_speed_history.iter().enumerate() {
                let x = plot.x + ((start_slot + i) as f32 / (slots - 1) as f32) * plot.w;
                let frac = (bps / scale_top).clamp(0.0, 1.0) as f32;
                let y = plot.y + plot.h - frac * plot.h;
                raw_pts.push((x, y));
            }
            let mut smooth_pts = Vec::with_capacity(raw_pts.len() * 3);
            for w in raw_pts.windows(2) {
                let (x0, y0) = w[0];
                let (x1, y1) = w[1];
                for s in 0..3 {
                    let t = s as f32 / 3.0;
                    let mu = 0.5 - 0.5 * (t * std::f32::consts::PI).cos();
                    smooth_pts.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * mu));
                }
            }
            if let Some(&last) = raw_pts.last() {
                smooth_pts.push(last);
            }
            let mut area_pts = Vec::with_capacity(smooth_pts.len() + 2);
            area_pts.extend_from_slice(&smooth_pts);
            let base_y = graph_r.y + graph_r.h - 1.0;
            area_pts.push((smooth_pts.last().unwrap().0, base_y));
            area_pts.push((smooth_pts.first().unwrap().0, base_y));
            gfx.fill_polygon(&area_pts, accent.with_alpha(0.18 * da));
            gfx.stroke_polyline(&smooth_pts, accent.with_alpha(0.94 * da), 1.8);
        } else if ratio > 0.0 {
            let base_y = graph_r.y + graph_r.h - 1.0;
            let bar_x1 = plot.x + plot.w * ratio;
            let wave_pts = [
                (plot.x, plot.y + plot.h * 0.65),
                (plot.x + plot.w * ratio * 0.5, plot.y + plot.h * 0.35),
                (bar_x1, plot.y + plot.h * 0.35),
            ];
            let area_pts = [
                (plot.x, plot.y + plot.h * 0.65),
                (plot.x + plot.w * ratio * 0.5, plot.y + plot.h * 0.35),
                (bar_x1, plot.y + plot.h * 0.35),
                (bar_x1, base_y),
                (plot.x, base_y),
            ];
            gfx.fill_polygon(&area_pts, accent.with_alpha(0.16 * da));
            gfx.stroke_polyline(&wave_pts, accent.with_alpha(0.88 * da), 1.6);
        }
        gfx.pop_clip();

        let speed_lbl = if snap.paused {
            "Paused".to_string()
        } else if snap.total_bytes > 0 {
            format!("Speed: {}", fmt_transfer_speed(snap.bytes_per_sec))
        } else {
            format!("Items: {} / {}", snap.completed_items, snap.total_items.max(snap.completed_items))
        };
        gfx.draw_text(
            &speed_lbl,
            Rect::new(graph_r.x + 8.0, graph_r.y + 4.0, graph_r.w * 0.6, 15.0),
            FontKey::Ui11,
            pal.text_primary.with_alpha(da),
            TextAlign::Left,
        );
        if snap.total_bytes > 0 && app.transfer_peak_bps > 0.0 {
            gfx.draw_text(
                &format!("Peak: {}", fmt_transfer_speed(app.transfer_peak_bps)),
                Rect::new(graph_r.x + 8.0, graph_r.y + 4.0, graph_r.w - 16.0, 15.0),
                FontKey::Ui105Semi,
                pal.text_dim.with_alpha(da),
                TextAlign::Right,
            );
        }

        let det_y = graph_r.y + graph_r.h + 8.0;
        let name_txt = if snap.current_item.is_empty() {
            "Name: Preparing...".to_string()
        } else {
            format!("Name: {}", snap.current_item)
        };
        gfx.draw_text(
            &name_txt,
            Rect::new(title_x, det_y, card.w - 24.0, 16.0),
            FontKey::Ui115,
            pal.text_secondary.with_alpha(da),
            TextAlign::Left,
        );

        let rem_items = snap.total_items.saturating_sub(snap.completed_items);
        let rem_bytes = snap.total_bytes.saturating_sub(snap.completed_bytes);
        let time_left = if snap.paused {
            "Time remaining: Paused".to_string()
        } else if let Some(eta) = snap.eta_secs {
            format!("Time remaining: About {}", crate::fs::format_eta_secs(eta))
        } else if snap.total_bytes > 0 {
            "Time remaining: Calculating...".to_string()
        } else {
            format!("Processed: {}/{}", snap.completed_items, snap.total_items.max(snap.completed_items))
        };
        let items_left = if snap.total_bytes > 0 {
            format!("{rem_items} item(s) ({})", format_size(rem_bytes))
        } else {
            format!("{rem_items} remaining")
        };
        gfx.draw_text(
            &time_left,
            Rect::new(title_x, det_y + 18.0, (card.w * 0.56).max(100.0), 15.0),
            FontKey::Ui11,
            pal.text_muted.with_alpha(da),
            TextAlign::Left,
        );
        gfx.draw_text(
            &items_left,
            Rect::new(card.x + card.w * 0.56, det_y + 18.0, card.w * 0.44 - 12.0, 15.0),
            FontKey::Ui11,
            pal.text_muted.with_alpha(da),
            TextAlign::Right,
        );
    }

    let bar_h = 4.0 + 1.0 * ease;
    let bar_r = Rect::new(card.x + 12.0, card.y + card.h - 14.0, card.w - 24.0, bar_h);
    let track_col = if pal.is_dark {
        Color::rgba(255, 255, 255, 0.12)
    } else {
        Color::rgba(0, 0, 0, 0.10)
    };
    gfx.fill_rounded_rect(bar_r, bar_h * 0.5, track_col);
    let fill_w = (bar_r.w * ratio).max(if ratio > 0.0 { 4.0 } else { 0.0 });
    if fill_w > 0.0 {
        gfx.fill_rounded_rect(Rect::new(bar_r.x, bar_r.y, fill_w, bar_r.h), bar_h * 0.5, accent);
    }
    gfx.pop_clip();
}

fn draw_toasts(app: &mut VelumApp, gfx: &Renderer, workspace: Rect, win: Rect, pal: &Palette) {
    if app.toasts.is_empty() {
        return;
    }

    let now = Instant::now();
    let max_card_w = if workspace.w > 120.0 {
        (workspace.w - 32.0).clamp(200.0, 420.0)
    } else {
        (win.w - 32.0).clamp(200.0, 420.0)
    };
    let copy_lbl = "Copy error";
    let copy_w = gfx.measure_text(copy_lbl, FontKey::Ui115) + 28.0;

    let pad_l = 12.0;
    let icon_w = 13.0;
    let gap_1 = 7.0;
    let gap_2 = 8.0;
    let close_w = 16.0;
    let pad_r = 7.0;
    let err_pad_l = 14.0;
    let err_pad_r = 10.0;
    let err_gap_1 = 9.0;
    let err_gap_2 = 10.0;
    let mut cur_bottom = win.h - 38.0;
    if app.transfer_active.is_some() && app.transfer_hud_rect.h > 0.0 {
        cur_bottom = cur_bottom.min((app.transfer_hud_rect.y - 8.0).max(48.0));
    }

    let mut toasts = std::mem::take(&mut app.toasts);
    for t in toasts.iter_mut().rev() {
        if !t.hovered && now >= t.expires_at {
            continue;
        }

        if (t.layout_cache_w - max_card_w).abs() > 1.0 {
            let text_w = gfx.measure_text(&t.compact_msg, FontKey::Ui12Medium);
            let inline_req_w = pad_l + icon_w + gap_1 + text_w + gap_2 + close_w + pad_r;
            let is_long_err = t.kind == ToastKind::Error
                && (t.message.contains('\n') || t.message.len() > 54 || inline_req_w > max_card_w);
            t.layout_cache_w = max_card_w;
            t.cached_text_w = text_w;
            t.cached_long_err = is_long_err;
            if is_long_err {
                let text_max_w = (max_card_w - err_pad_l - icon_w - err_gap_1 - close_w - err_gap_2 - err_pad_r).max(110.0);
                let (lines, _) = wrap_toast_lines(gfx, &t.message, text_max_w, 3);
                let longest = lines
                    .iter()
                    .map(|l| gfx.measure_text(l, FontKey::Ui12Medium))
                    .fold(0.0_f32, f32::max);
                t.cached_longest_w = longest;
                t.cached_lines = lines;
            } else {
                t.cached_lines.clear();
                t.cached_longest_w = text_w;
            }
        }

        let is_long_err = t.cached_long_err;
        let (t_pad_l, t_gap_1, t_gap_2, t_pad_r) = if is_long_err {
            (err_pad_l, err_gap_1, err_gap_2, err_pad_r)
        } else {
            (pad_l, gap_1, gap_2, pad_r)
        };
        let (w, h, radius) = if is_long_err {
            let content_w = t.cached_longest_w.max(copy_w + 12.0);
            let card_w = (t_pad_l + icon_w + t_gap_1 + content_w + t_gap_2 + close_w + t_pad_r)
                .clamp(180.0, max_card_w);
            let text_h = (t.cached_lines.len().max(1) as f32 * 16.5).max(19.0);
            let card_h = 10.0 + text_h + 9.0 + 22.0 + 9.0;
            (card_w, card_h, 10.0)
        } else {
            let inline_req_w = t_pad_l + icon_w + t_gap_1 + t.cached_text_w + t_gap_2 + close_w + t_pad_r;
            (inline_req_w.clamp(96.0, max_card_w), 28.0, 14.0)
        };

        t.target_y = cur_bottom - h;
        if t.anim_y < 0.0 {
            t.anim_y = t.target_y + 8.0;
        }
        cur_bottom -= h + 8.0;

        let anims_on = app.animations_enabled();
        let elapsed = (now - t.created_at).as_secs_f32();
        let rem = if t.hovered { 1.0 } else { (t.expires_at - now).as_secs_f32() };
        let (alpha, exit_dy) = if anims_on {
            let t_in = (elapsed / 0.16).clamp(0.0, 1.0);
            let ease_in = 1.0 - (1.0 - t_in).powi(3);
            let t_out = (rem / 0.20).clamp(0.0, 1.0);
            let ease_out = t_out * t_out * (3.0 - 2.0 * t_out);
            (ease_in * ease_out, 5.0 * (1.0 - ease_out))
        } else {
            (1.0, 0.0)
        };

        let cx = if workspace.w > 120.0 {
            workspace.x + (workspace.w - w) * 0.5
        } else {
            (win.w - w) * 0.5
        };
        let r = Rect::new(cx.round(), t.anim_y + exit_dy, w, h);
        t.rect = r;
        t.hovered = r.contains(app.mouse_x, app.mouse_y);

        let (bg, border, text_col, close_col, close_hov_col, accent_col) = if pal.is_dark {
            let acc = match t.kind {
                ToastKind::Success => Color::rgb(0x34, 0xd3, 0x99),
                ToastKind::Warning => Color::rgb(0xfb, 0xbf, 0x24),
                ToastKind::Error => Color::rgb(0xf8, 0x71, 0x71),
                ToastKind::Info | ToastKind::Loading => Color::rgb(0x38, 0xbd, 0xf8),
            };
            let brd = if t.kind == ToastKind::Error {
                acc.with_alpha(0.28)
            } else if t.kind == ToastKind::Warning {
                acc.with_alpha(0.22)
            } else {
                Color::rgba(255, 255, 255, 0.09)
            };
            (
                Color::rgba(0x24, 0x25, 0x29, 0.96),
                brd,
                Color::rgb(0xe4, 0xe4, 0xe7),
                Color::rgb(0x71, 0x71, 0x7a),
                Color::rgb(0xe4, 0xe4, 0xe7),
                acc,
            )
        } else {
            let acc = match t.kind {
                ToastKind::Success => Color::rgb(0x10, 0xb9, 0x81),
                ToastKind::Warning => Color::rgb(0xd9, 0x77, 0x06),
                ToastKind::Error => Color::rgb(0xef, 0x44, 0x44),
                ToastKind::Info | ToastKind::Loading => Color::rgb(0x02, 0x84, 0xc7),
            };
            let brd = if t.kind == ToastKind::Error {
                acc.with_alpha(0.30)
            } else if t.kind == ToastKind::Warning {
                acc.with_alpha(0.25)
            } else {
                Color::rgba(0, 0, 0, 0.09)
            };
            (
                Color::rgba(0xff, 0xff, 0xff, 0.98),
                brd,
                Color::rgb(0x27, 0x27, 0x2a),
                Color::rgb(0x71, 0x71, 0x7a),
                Color::rgb(0x18, 0x18, 0x1b),
                acc,
            )
        };

        gfx.fill_rounded_rect(r, radius, bg.with_alpha(bg.a * alpha));
        gfx.stroke_rounded_rect(r, radius, border.with_alpha(border.a * alpha), 1.0);
        push_hit(app, r, HitAction::Noop, CursorKind::Arrow, None);

        let ix = r.x + t_pad_l;
        let iy = if is_long_err {
            r.y + 11.5
        } else {
            r.y + (h - icon_w) * 0.5
        };
        let icx = ix + icon_w * 0.5;
        let icy = iy + icon_w * 0.5;

        let icon_col = accent_col.with_alpha(alpha);
        match t.kind {
            ToastKind::Success => {
                draw_ui_checkmark(gfx, Rect::new(ix, iy, icon_w, icon_w), icon_col, 1.55);
            }
            ToastKind::Warning => {
                gfx.draw_round_line(icx, iy + 1.5, ix + icon_w - 1.0, iy + icon_w - 1.5, icon_col, 1.35);
                gfx.draw_round_line(ix + icon_w - 1.0, iy + icon_w - 1.5, ix + 1.0, iy + icon_w - 1.5, icon_col, 1.35);
                gfx.draw_round_line(ix + 1.0, iy + icon_w - 1.5, icx, iy + 1.5, icon_col, 1.35);
                gfx.draw_round_line(icx, iy + 4.8, icx, iy + 8.0, icon_col, 1.3);
                gfx.fill_ellipse(icx, iy + 9.9, 0.8, 0.8, icon_col);
            }
            ToastKind::Error => {
                let s = icon_w / 24.0;
                gfx.draw_round_line(ix + 6.5 * s, iy + 6.5 * s, ix + 17.5 * s, iy + 17.5 * s, icon_col, 1.55);
                gfx.draw_round_line(ix + 17.5 * s, iy + 6.5 * s, ix + 6.5 * s, iy + 17.5 * s, icon_col, 1.55);
            }
            ToastKind::Info => {
                let ring_col = if pal.is_dark {
                    Color::rgba(255, 255, 255, 0.85 * alpha)
                } else {
                    Color::rgba(0x27, 0x27, 0x2a, 0.8 * alpha)
                };
                gfx.stroke_ellipse(icx, icy, 5.8, 5.8, ring_col, 1.05);
                gfx.fill_ellipse(icx, icy - 2.4, 0.85, 0.85, icon_col);
                gfx.draw_round_line(icx, icy - 0.3, icx, icy + 3.0, icon_col, 1.25);
            }
            ToastKind::Loading => {
                gfx.stroke_ellipse(icx, icy, 5.0, 5.0, icon_col.with_alpha(0.22 * alpha), 1.4);
                let base_ang = if app.animations_enabled() { elapsed * 7.2 } else { 0.0 };
                let mut arc_pts = [(0.0f32, 0.0f32); 9];
                for (si, pt) in arc_pts.iter_mut().enumerate() {
                    let a = base_ang + (si as f32 / 8.0) * 3.8;
                    *pt = (icx + a.cos() * 5.0, icy + a.sin() * 5.0);
                }
                gfx.stroke_polyline(&arc_pts, icon_col, 1.55);
            }
        }

        let text_x = ix + icon_w + t_gap_1;
        let text_max_w = (r.x + r.w - t_pad_r - close_w - t_gap_2 - text_x).max(20.0);

        if is_long_err {
            let mut ly = r.y + 10.0;
            for line in &t.cached_lines {
                gfx.draw_text(
                    line,
                    Rect::new(text_x, ly, text_max_w, 16.5),
                    FontKey::Ui12Medium,
                    text_col.with_alpha(alpha),
                    TextAlign::Left,
                );
                ly += 16.5;
            }

            let copy_r = Rect::new(r.x + r.w - t_pad_r - copy_w, r.y + h - 31.0, copy_w, 22.0);
            let copy_hov = copy_r.contains(app.mouse_x, app.mouse_y);
            let copy_press = rect_pressed(app, copy_r);
            let copy_bg = if pal.is_dark {
                if copy_press {
                    Color::rgba(255, 255, 255, 0.16 * alpha)
                } else if copy_hov {
                    Color::rgba(255, 255, 255, 0.10 * alpha)
                } else {
                    Color::rgba(255, 255, 255, 0.055 * alpha)
                }
            } else if copy_press {
                Color::rgba(0, 0, 0, 0.13 * alpha)
            } else if copy_hov {
                Color::rgba(0, 0, 0, 0.08 * alpha)
            } else {
                Color::rgba(0, 0, 0, 0.045 * alpha)
            };
            let copy_brd = pal.border_subtle.with_alpha(pal.border_subtle.a * alpha);
            gfx.fill_rounded_rect(copy_r, 5.0, copy_bg);
            gfx.stroke_rounded_rect(copy_r, 5.0, copy_brd, 0.9);
            let copy_fg = if copy_hov || copy_press { text_col } else { pal.text_secondary }.with_alpha(alpha);
            gfx.draw_text(
                theme::icons::COPY,
                Rect::new(copy_r.x + 6.5, copy_r.y, 12.0, copy_r.h),
                FontKey::Icon10,
                copy_fg,
                TextAlign::Center,
            );
            gfx.draw_text(
                copy_lbl,
                Rect::new(copy_r.x + 21.5, copy_r.y, copy_r.w - 27.0, copy_r.h),
                FontKey::Ui115,
                copy_fg,
                TextAlign::Left,
            );
            push_hit(app, copy_r, HitAction::ToastCopyError(t.id), CursorKind::Pointer, Some("Copy full error message"));
        } else {
            let text_r = Rect::new(text_x, r.y, text_max_w, h);
            gfx.push_clip(text_r);
            gfx.draw_text(&t.compact_msg, text_r, FontKey::Ui12Medium, text_col.with_alpha(alpha), TextAlign::Left);
            gfx.pop_clip();
        }

        let close_y = if is_long_err { r.y + 8.5 } else { r.y + (h - close_w) * 0.5 };
        let close_r = Rect::new(r.x + r.w - t_pad_r - close_w, close_y, close_w, close_w);
        let c_hov = close_r.contains(app.mouse_x, app.mouse_y);
        let c_press = rect_pressed(app, close_r);
        if c_press {
            let press_fill = if pal.is_dark {
                Color::rgba(255, 255, 255, 0.16 * alpha)
            } else {
                Color::rgba(0, 0, 0, 0.12 * alpha)
            };
            gfx.fill_rounded_rect(close_r, close_w * 0.5, press_fill);
        } else if c_hov {
            let hov_fill = if pal.is_dark {
                Color::rgba(255, 255, 255, 0.10 * alpha)
            } else {
                Color::rgba(0, 0, 0, 0.07 * alpha)
            };
            gfx.fill_rounded_rect(close_r, close_w * 0.5, hov_fill);
        }
        let cc = if c_hov || c_press { close_hov_col } else { close_col }.with_alpha(alpha);
        let ccx = close_r.x + close_r.w * 0.5;
        let ccy = close_r.y + close_r.h * 0.5;
        gfx.draw_round_line(ccx - 2.9, ccy - 2.9, ccx + 2.9, ccy + 2.9, cc, 1.3);
        gfx.draw_round_line(ccx + 2.9, ccy - 2.9, ccx - 2.9, ccy + 2.9, cc, 1.3);
        push_hit(app, close_r, HitAction::ToastDismiss(t.id), CursorKind::Pointer, None);
    }
    app.toasts = toasts;
}

fn scrollbar_alpha(app: &VelumApp, rect: Rect, target: Option<ScrollTarget>) -> f32 {
    if target.is_some() && app.scrollbar_drag.is_some_and(|d| Some(d.target) == target) {
        return 1.0;
    }
    let near_edge = if matches!(target, Some(ScrollTarget::MillerHoriz(_))) {
        app.mouse_x >= rect.x
            && app.mouse_x <= rect.x + rect.w
            && app.mouse_y >= rect.y + rect.h - 14.0
            && app.mouse_y <= rect.y + rect.h
    } else {
        app.mouse_x >= rect.x + rect.w - 18.0
            && app.mouse_x <= rect.x + rect.w
            && app.mouse_y >= rect.y
            && app.mouse_y <= rect.y + rect.h
    };
    if near_edge {
        return 1.0;
    }
    let Some(ts) = app.scroll_active_at else {
        return 0.0;
    };
    let el = Instant::now().saturating_duration_since(ts).as_secs_f32();
    if !app.animations_enabled() {
        return if el < 0.90 { 1.0 } else { 0.0 };
    }
    if el < 0.90 {
        1.0
    } else if el < 1.35 {
        (1.0 - (el - 0.90) / 0.45).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn draw_scrollbar_interactive(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    content_h: f32,
    scroll_y: f32,
    target: Option<ScrollTarget>,
    pal: &Palette,
) {
    if content_h <= rect.h + 1.0 || rect.h <= 20.0 {
        return;
    }
    let ratio = (rect.h / content_h).clamp(0.08, 1.0);
    let thumb_h = (rect.h * ratio).max(26.0).min(rect.h * 0.9);
    let max_scroll = (content_h - rect.h).max(1.0);
    let progress = (scroll_y / max_scroll).clamp(0.0, 1.0);
    let thumb_y = rect.y + progress * (rect.h - thumb_h);
    let track_r = Rect::new(rect.x + rect.w - 13.0, rect.y, 13.0, rect.h);
    if let Some(t) = target {
        push_hit(
            app,
            track_r,
            HitAction::ScrollbarDrag {
                target: t,
                track_rect: track_r,
                thumb_span: thumb_h,
                content_h,
                view_h: rect.h,
            },
            CursorKind::Arrow,
            None,
        );
    }
    let alpha = scrollbar_alpha(app, rect, target);
    if alpha <= 0.01 {
        return;
    }
    let bar_w = if target.is_some() && (app.scrollbar_drag.is_some_and(|d| Some(d.target) == target) || track_r.contains(app.mouse_x, app.mouse_y)) {
        6.5
    } else {
        5.0
    };
    let bar_r = Rect::new(rect.x + rect.w - bar_w - 3.0, thumb_y + 2.0, bar_w, (thumb_h - 4.0).max(12.0));
    gfx.fill_rounded_rect(bar_r, bar_w * 0.5, pal.scrollbar_thumb.with_alpha(pal.scrollbar_thumb.a * alpha));
}

fn draw_hscrollbar_interactive(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    content_w: f32,
    scroll_x: f32,
    target: ScrollTarget,
    pal: &Palette,
) {
    if content_w <= rect.w + 1.0 || rect.w <= 40.0 {
        return;
    }
    let ratio = (rect.w / content_w).clamp(0.08, 1.0);
    let thumb_w = (rect.w * ratio).max(32.0).min((rect.w - 4.0).max(8.0));
    let max_scroll = (content_w - rect.w).max(1.0);
    let progress = (scroll_x / max_scroll).clamp(0.0, 1.0);
    let thumb_x = rect.x + progress * (rect.w - thumb_w);
    let track_r = Rect::new(rect.x, rect.y + rect.h - 11.0, rect.w, 11.0);
    push_hit(
        app,
        track_r,
        HitAction::ScrollbarDrag {
            target,
            track_rect: track_r,
            thumb_span: thumb_w,
            content_h: content_w,
            view_h: rect.w,
        },
        CursorKind::Arrow,
        None,
    );
    let alpha = scrollbar_alpha(app, rect, Some(target));
    if alpha <= 0.01 {
        return;
    }
    let bar_h = if app.scrollbar_drag.is_some_and(|d| d.target == target) || track_r.contains(app.mouse_x, app.mouse_y) {
        6.5
    } else {
        5.0
    };
    let bar_r = Rect::new(thumb_x + 2.0, rect.y + rect.h - bar_h - 2.5, (thumb_w - 4.0).max(14.0), bar_h);
    gfx.fill_rounded_rect(bar_r, bar_h * 0.5, pal.scrollbar_thumb.with_alpha(pal.scrollbar_thumb.a * alpha));
}

fn ensure_icon_for_entry(app: &mut VelumApp, entry: &FileEntry, is_grid: bool) {
    ensure_icon_for_entry_px(app, entry, if is_grid { 128 } else { 48 });
}

fn ensure_icon_for_entry_px(app: &mut VelumApp, entry: &FileEntry, size_px: i32) {
    app.queue_entry_icon_prioritized(entry, size_px, true);
}

fn draw_entry_icon(app: &VelumApp, gfx: &Renderer, entry: &FileEntry, rect: Rect, size: f32, pal: &Palette) {
    draw_entry_icon_px(app, gfx, entry, rect, size, if size >= 40.0 { 128 } else { 48 }, pal);
}

fn special_folder_bitmap<'a>(
    app: &'a VelumApp,
    path: &std::path::Path,
) -> Option<&'a windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
    let hint = {
        let mut buf = app.special_probe_buf.borrow_mut();
        super::normalize_cut_key_into(path, &mut buf);
        if buf.contains('/') {
            let norm = buf.replace('/', "\\");
            buf.clear();
            buf.push_str(&norm);
        }
        app.special_folder_map.get(buf.as_str())
    };
    match hint {
        Some(super::SpecialFolderHint::Qa { qa_key, nav_key }) => {
            app.icon_cache.get(*qa_key).or_else(|| app.icon_cache.get(*nav_key))
        }
        Some(super::SpecialFolderHint::Cloud {
            nav_key,
            logo_light,
            logo_dark,
            is_onedrive,
        }) => {
            let logo_key = if app.palette.is_dark { *logo_light } else { *logo_dark };
            if let Some(bmp) = logo_key.and_then(|k| app.icon_cache.get(k)) {
                return Some(bmp);
            }
            if *is_onedrive {
                app.icon_cache
                    .get(nav_key.as_str())
                    .or_else(|| app.icon_cache.get("stock:onedrive"))
            } else {
                app.icon_cache.get(nav_key.as_str())
            }
        }
        Some(super::SpecialFolderHint::Drive { drv_key, nav_key }) => {
            app.icon_cache
                .get(drv_key.as_str())
                .or_else(|| app.icon_cache.get(nav_key.as_str()))
        }
        None => None,
    }
}

fn draw_entry_icon_px(app: &VelumApp, gfx: &Renderer, entry: &FileEntry, rect: Rect, size: f32, thumb_px: i32, pal: &Palette) {
    let is_non_empty_dir = if entry.is_dir {
        app.dir_non_empty
            .get(&entry.path)
            .copied()
            .or_else(|| app.folder_sizes.get(&entry.path).map(|(b, _)| *b > 0))
            .unwrap_or(false)
    } else {
        false
    };
    let item_opacity = if app.is_path_cut(&entry.path) {
        0.45
    } else if entry.is_hidden {
        0.58
    } else {
        1.0
    };

    if app.settings.icon_style == crate::theme::IconStyle::Windows {
        use std::fmt::Write;
        let ext_low = entry.ext.as_str();
        let allow_media_thumb = app.settings.show_thumbnails
            || matches!(entry.kind, FileKind::App)
            || matches!(ext_low, "exe" | "lnk" | "url" | "ico" | "cur" | "msi" | "appx" | "msix");

        let lookup_thumb_px = |px: i32, path_s: &str| {
            let mut buf = app.icon_probe_buf.borrow_mut();
            buf.clear();
            let _ = write!(&mut buf, "thumb:{px}:{path_s}");
            let hit = app.icon_cache.get(buf.as_str());
            if hit.is_some() {
                app.touch_icon_lru(buf.as_str());
            }
            hit
        };
        let lookup_ext = |prefix: &str| {
            let mut buf = app.icon_probe_buf.borrow_mut();
            buf.clear();
            let _ = write!(&mut buf, "{prefix}{ext_low}");
            let hit = app.icon_cache.get(buf.as_str());
            if hit.is_some() {
                app.touch_icon_lru(buf.as_str());
            }
            hit
        };

        let bmp = if entry.is_dir {
            if is_non_empty_dir {
                if thumb_px >= 64 {
                    special_folder_bitmap(app, &entry.path)
                        .or_else(|| app.icon_cache.get("__folder_full_jumbo__"))
                        .or_else(|| app.icon_cache.get("__folder_jumbo__"))
                        .or_else(|| app.icon_cache.get("__folder_full_sm__"))
                        .or_else(|| app.icon_cache.get("__folder_sm__"))
                } else {
                    special_folder_bitmap(app, &entry.path)
                        .or_else(|| app.icon_cache.get("__folder_full_sm__"))
                        .or_else(|| app.icon_cache.get("__folder_sm__"))
                        .or_else(|| app.icon_cache.get("__folder_full_jumbo__"))
                        .or_else(|| app.icon_cache.get("__folder_jumbo__"))
                }
            } else if thumb_px >= 64 {
                special_folder_bitmap(app, &entry.path)
                    .or_else(|| app.icon_cache.get("__folder_jumbo__"))
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
            } else {
                special_folder_bitmap(app, &entry.path)
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
                    .or_else(|| app.icon_cache.get("__folder_jumbo__"))
            }
        } else {
            let ext_bmp = if thumb_px >= 64 {
                lookup_ext("ext_lg:").or_else(|| lookup_ext("ext_sm:"))
            } else {
                lookup_ext("ext_sm:").or_else(|| lookup_ext("ext_lg:"))
            };
            if allow_media_thumb {
                let path_s = entry.path.to_string_lossy();
                let thumb_bmp = if thumb_px < 64 {
                    lookup_thumb_px(48, &path_s).or_else(|| lookup_thumb_px(256, &path_s))
                } else {
                    lookup_thumb_px(256, &path_s)
                };
                thumb_bmp.or(ext_bmp)
            } else {
                ext_bmp
            }
        };

        if let Some(b) = bmp {
            let (bw, bh) = Renderer::bitmap_size(b);
            let max_side = size.min(rect.w).min(rect.h);
            let scale = (max_side / bw.max(1.0)).min(max_side / bh.max(1.0));
            let dw = bw * scale;
            let dh = bh * scale;
            let dst = Rect::new(
                rect.x + (rect.w - dw) * 0.5,
                rect.y + (rect.h - dh) * 0.5,
                dw,
                dh,
            );
            gfx.draw_bitmap(b, dst, item_opacity);
            return;
        }
    }

    let fk = if size >= 68.0 {
        FontKey::Icon44
    } else if size >= 44.0 {
        FontKey::Icon32
    } else if size >= 24.0 {
        FontKey::Icon22
    } else {
        FontKey::Icon14
    };
    let col = match entry.kind {
        FileKind::Folder => {
            if is_non_empty_dir {
                theme::ACCENT_AMBER
            } else {
                theme::ACCENT_AMBER.with_alpha(0.65)
            }
        }
        FileKind::Image | FileKind::Code => theme::ACCENT_CYAN,
        FileKind::Video | FileKind::Audio => theme::ACCENT_PURPLE,
        FileKind::Pdf | FileKind::Archive => theme::ACCENT_RED,
        FileKind::Sheet => theme::ACCENT_GREEN,
        FileKind::Document | FileKind::App => pal.text_primary,
        FileKind::File => pal.text_secondary,
    };
    let glyph = if entry.is_dir && is_non_empty_dir {
        theme::icons::FOLDER_OPEN
    } else {
        entry.kind.icon_glyph()
    };
    gfx.draw_text(glyph, rect, fk, col.with_alpha(col.a * item_opacity), TextAlign::Center);
}

fn display_entry_name<'a>(entry: &'a FileEntry, show_extensions: bool, is_search_mode: bool) -> &'a str {
    if is_search_mode {
        return &entry.display_rel;
    }
    if !show_extensions && !entry.is_dir && !entry.ext.is_empty() {
        let dot_ext_len = entry.ext.len() + 1;
        if entry.name.len() > dot_ext_len {
            let cut = entry.name.len() - dot_ext_len;
            if entry.name.is_char_boundary(cut) && entry.name.as_bytes()[cut] == b'.' {
                return &entry.name[..cut];
            }
        }
    }
    &entry.name
}

fn display_modified_label<'a>(entry: &'a FileEntry, fmt: crate::theme::DateFormat) -> std::borrow::Cow<'a, str> {
    match fmt {
        crate::theme::DateFormat::Relative => std::borrow::Cow::Borrowed(&entry.modified_label),
        crate::theme::DateFormat::Exact24 => {
            if entry.modified_unix == 0 {
                std::borrow::Cow::Borrowed(&entry.modified_label)
            } else {
                std::borrow::Cow::Owned(crate::fs::format_exact_date(entry.modified_unix, true))
            }
        }
        crate::theme::DateFormat::Exact12 => {
            if entry.modified_unix == 0 {
                std::borrow::Cow::Borrowed(&entry.modified_label)
            } else {
                std::borrow::Cow::Owned(crate::fs::format_exact_date(entry.modified_unix, false))
            }
        }
    }
}

fn git_state_for_entry(pane: &PaneState, entry: &FileEntry) -> Option<GitFileState> {
    let git = pane.git.as_ref()?;
    if entry.is_dir {
        git.folder_dirty.get(&entry.path).copied()
    } else {
        git.statuses.get(&entry.path).copied()
    }
}

fn git_badge_spec(pane: &PaneState, entry: &FileEntry, st: GitFileState) -> (Color, &'static str) {
    if entry.is_dir {
        let tip = if pane.git.as_ref().is_some_and(|g| g.folder_staged.contains_key(&entry.path)) {
            "Contains staged changes — click to stage folder"
        } else {
            "Contains changes — click to stage folder"
        };
        return (git_state_color(st), tip);
    }
    if let Some(ref g) = pane.git {
        let staged = g.staged_paths.contains(&entry.path);
        let unstaged = g.unstaged_paths.contains(&entry.path);
        if staged && !unstaged {
            return (theme::ACCENT_GREEN, "Staged — click to unstage");
        }
        if st == GitFileState::Conflict {
            return (theme::ACCENT_RED, "Conflict — click to mark resolved");
        }
        if st == GitFileState::Untracked {
            return (theme::ACCENT_CYAN, "Untracked — click to stage");
        }
        if staged && unstaged {
            return (theme::ACCENT_AMBER, "Partially staged — click to stage all");
        }
        if st == GitFileState::Deleted {
            return (theme::ACCENT_RED, "Deleted — click to stage");
        }
        return (theme::ACCENT_AMBER, "Modified — click to stage");
    }
    (git_state_color(st), "Click to stage")
}

fn remote_host_label(url: &str) -> &'static str {
    if url.contains("github.com") {
        "GitHub"
    } else if url.contains("gitlab.") {
        "GitLab"
    } else if url.contains("bitbucket.") {
        "Bitbucket"
    } else if url.contains("codeberg.") {
        "Codeberg"
    } else {
        "Remote"
    }
}

fn draw_git_mode_bar(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let Some(g) = app.panes[pane_idx].git.clone() else {
        return;
    };
    gfx.draw_line(rect.x, rect.y + rect.h - 0.5, rect.x + rect.w, rect.y + rect.h - 0.5, pal.border_subtle, 1.0);

    let tree_open = app.panes[pane_idx].git_tree_open;
    let changes_only = app.panes[pane_idx].git_changes_only && !tree_open;
    let all_active = !changes_only && !tree_open;
    let total_changes = g.changed_entries.len();

    let mut lx = rect.x + 14.0;
    let pill_y = rect.y + 5.0;
    let pill_h = 22.0;

    let all_w = 34.0;
    let all_r = Rect::new(lx, pill_y, all_w, pill_h);
    let chg_lbl = if total_changes > 0 {
        format!("Changes ({total_changes})")
    } else {
        "Changes".to_string()
    };
    let chg_w = gfx.measure_text(&chg_lbl, FontKey::Ui115) + 16.0;
    let chg_r = Rect::new(all_r.x + all_w + 4.0, pill_y, chg_w, pill_h);
    let tree_lbl = "Git Tree";
    let tree_w = gfx.measure_text(tree_lbl, FontKey::Ui115) + 28.0;
    let tree_r = Rect::new(chg_r.x + chg_w + 4.0, pill_y, tree_w, pill_h);

    let active_r = if tree_open { tree_r } else if changes_only { chg_r } else { all_r };
    app.git_mode_target = Some((pane_idx, active_r.x - rect.x, active_r.w));
    if app.animations_enabled() {
        let cur_pill = match app.git_mode_pill {
            Some((pi, px, pw)) if pi == pane_idx => (px, pw),
            _ => {
                let rel_x = active_r.x - rect.x;
                app.git_mode_pill = Some((pane_idx, rel_x, active_r.w));
                (rel_x, active_r.w)
            }
        };
        gfx.fill_rounded_rect(Rect::new(rect.x + cur_pill.0, pill_y, cur_pill.1, pill_h), 5.0, pal.bg_selected);
    } else {
        app.git_mode_pill = Some((pane_idx, active_r.x - rect.x, active_r.w));
        gfx.fill_rounded_rect(active_r, 5.0, pal.bg_selected);
    }

    let all_hov = ui_hovered(app, all_r);
    let all_press = ui_pressed(app, all_r);
    if !all_active && (all_hov || all_press) {
        gfx.fill_rounded_rect(all_r, 5.0, if all_press { pal.bg_pressed } else { hover_fill_color(app, pal) });
    }
    gfx.draw_text("All", all_r, FontKey::Ui115, if all_active || all_press { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
    push_hit(app, all_r, HitAction::StatusGitChangesFilter(false), CursorKind::Pointer, Some("Show all files in folder"));

    let chg_hov = ui_hovered(app, chg_r);
    let chg_press = ui_pressed(app, chg_r);
    if !changes_only && (chg_hov || chg_press) {
        gfx.fill_rounded_rect(chg_r, 5.0, if chg_press { pal.bg_pressed } else { hover_fill_color(app, pal) });
    }
    gfx.draw_text(&chg_lbl, chg_r, FontKey::Ui115, if changes_only || chg_press { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
    push_hit(app, chg_r, HitAction::StatusGitChangesFilter(true), CursorKind::Pointer, Some("Show all modified and untracked files in repository"));

    let tree_hov = ui_hovered(app, tree_r);
    let tree_press = ui_pressed(app, tree_r);
    if !tree_open && (tree_hov || tree_press) {
        gfx.fill_rounded_rect(tree_r, 5.0, if tree_press { pal.bg_pressed } else { hover_fill_color(app, pal) });
    }
    let tree_col = if tree_open || tree_press { pal.text_primary } else { pal.text_muted };
    draw_git_tree_icon(gfx, Rect::new(tree_r.x + 7.0, tree_r.y + 5.0, 12.0, 12.0), tree_col);
    gfx.draw_text(tree_lbl, Rect::new(tree_r.x + 21.0, tree_r.y, tree_r.w - 25.0, tree_r.h), FontKey::Ui115, tree_col, TextAlign::Left);
    push_hit(app, tree_r, HitAction::StatusGitToggleTree, CursorKind::Pointer, Some("View commit graph and history"));
    lx = tree_r.x + tree_w + 8.0;

    if changes_only || tree_open {
        let diff_split = app.panes[pane_idx].git_tree.diff_split;
        let all_collapsed = if changes_only {
            let wd = &app.panes[pane_idx].git_tree.working_diffs;
            let wc = &app.panes[pane_idx].git_tree.working_collapsed;
            !wd.is_empty() && wd.iter().all(|f| wc.contains(&f.path))
        } else if let Some(d) = app.panes[pane_idx]
            .git_tree
            .selected_sha
            .as_ref()
            .and_then(|s| app.panes[pane_idx].git_tree.details_cache.get(s))
        {
            let cc = &app.panes[pane_idx].git_tree.collapsed_files;
            !d.files.is_empty() && d.files.iter().all(|f| cc.contains(&f.path))
        } else {
            false
        };

        gfx.draw_line(lx, pill_y + 4.0, lx, pill_y + pill_h - 4.0, pal.border_subtle, 1.0);
        lx += 8.0;

        let btn_w = 24.0;
        let col_r = Rect::new(lx, pill_y, btn_w, pill_h);
        let col_hov = ui_hovered(app, col_r);
        let col_press = ui_pressed(app, col_r);
        if let Some(bg) = interactive_bg(col_hov, col_press, false, false, pal) {
            gfx.fill_rounded_rect(col_r, 5.0, bg);
        }
        let col_fg = if col_hov || col_press { pal.text_primary } else { pal.text_secondary };
        draw_diff_collapse_icon(gfx, col_r, all_collapsed, col_fg);
        push_hit(
            app,
            col_r,
            HitAction::GitDiffCollapseToggleAll,
            CursorKind::Pointer,
            Some(if all_collapsed { "Expand all file diffs" } else { "Collapse all file diffs" }),
        );
        lx += btn_w + 3.0;

        let u_r = Rect::new(lx, pill_y, btn_w, pill_h);
        let u_hov = ui_hovered(app, u_r);
        let u_press = ui_pressed(app, u_r);
        if !diff_split {
            gfx.fill_rounded_rect(u_r, 5.0, pal.bg_selected);
            gfx.stroke_rounded_rect(u_r, 5.0, pal.border_subtle, 1.0);
        } else if let Some(bg) = interactive_bg(u_hov, u_press, false, false, pal) {
            gfx.fill_rounded_rect(u_r, 5.0, bg);
        }
        draw_diff_unified_icon(gfx, u_r, if !diff_split || u_hov || u_press { pal.text_primary } else { pal.text_muted });
        push_hit(app, u_r, HitAction::GitDiffToggleSplit(false), CursorKind::Pointer, Some("Unified diff view"));
        lx += btn_w + 3.0;

        let s_r = Rect::new(lx, pill_y, btn_w, pill_h);
        let s_hov = ui_hovered(app, s_r);
        let s_press = ui_pressed(app, s_r);
        if diff_split {
            gfx.fill_rounded_rect(s_r, 5.0, pal.bg_selected);
            gfx.stroke_rounded_rect(s_r, 5.0, pal.border_subtle, 1.0);
        } else if let Some(bg) = interactive_bg(s_hov, s_press, false, false, pal) {
            gfx.fill_rounded_rect(s_r, 5.0, bg);
        }
        draw_diff_split_icon(gfx, s_r, if diff_split || s_hov || s_press { pal.text_primary } else { pal.text_muted });
        push_hit(app, s_r, HitAction::GitDiffToggleSplit(true), CursorKind::Pointer, Some("Split diff view"));
        lx += btn_w + 4.0;

        let f_r = Rect::new(lx, pill_y, btn_w, pill_h);
        let f_on = app.panes[pane_idx].git_tree.diff_search.open;
        let f_hov = ui_hovered(app, f_r);
        if f_on {
            gfx.fill_rounded_rect(f_r, 5.0, pal.bg_selected);
        } else if f_hov {
            gfx.fill_rounded_rect(f_r, 5.0, pal.bg_hover);
        }
        gfx.draw_text(theme::icons::SEARCH, f_r, FontKey::Icon10, if f_on || f_hov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
        push_hit(app, f_r, HitAction::DiffSearchOpen, CursorKind::Pointer, Some("Find in diff (Ctrl+F)"));
        lx += btn_w + 4.0;
    }

    if g.root.join(".gitmodules").exists() {
        let sm_w = 84.0;
        let sm_r = Rect::new(lx, pill_y, sm_w, pill_h);
        let sm_hov = ui_hovered(app, sm_r);
        if sm_hov {
            gfx.fill_rounded_rect(sm_r, 5.0, pal.bg_hover);
        }
        gfx.draw_text("Submodules", sm_r, FontKey::Ui11, if sm_hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
        push_hit(app, sm_r, HitAction::GitSubmodulesOpen, CursorKind::Pointer, Some("View Git submodules"));
        lx += sm_w + 6.0;
    }

    if !app.panes[pane_idx].git.as_ref().is_some_and(|g| g.conflict_paths.is_empty()) || g.operation.is_some() {
        let mut op_lbl = g
            .operation
            .map(|o| o.label().to_string())
            .unwrap_or_else(|| "Conflict".to_string());
        if !g.conflict_paths.is_empty() {
            op_lbl.push_str(&format!(" ({})", g.conflict_paths.len()));
        }
        let ow = gfx.measure_text(&op_lbl, FontKey::Ui11) + 12.0;
        let or = Rect::new(lx, pill_y + 1.0, ow, pill_h - 2.0);
        gfx.fill_rounded_rect(or, 5.0, theme::ACCENT_AMBER.with_alpha(0.16));
        gfx.draw_text(&op_lbl, or, FontKey::Ui11, theme::ACCENT_AMBER, TextAlign::Center);
        lx += ow + 6.0;
    }

    let mut rx = rect.x + rect.w - if app.dual_pane { 34.0 } else { 12.0 };
    let mut push_right_btn = |lbl: &str, icon: Option<&str>, primary: bool, act: HitAction, tip: Option<&'static str>| {
        let icon_w = if icon.is_some() { 14.0 } else { 0.0 };
        let pad_x = if primary { 18.0 } else { 14.0 };
        let w = gfx.measure_text(lbl, FontKey::Ui115) + icon_w + pad_x;
        if rx - w < lx + 8.0 {
            return;
        }
        let r = Rect::new(rx - w, pill_y, w, pill_h);
        let hov = ui_hovered(app, r);
        let press = ui_pressed(app, r);
        let txt_col = if primary {
            let (bg, fg) = primary_btn_colors(hov, press, pal);
            gfx.fill_rounded_rect(r, 6.0, bg);
            fg
        } else {
            if let Some(bg) = interactive_bg(hov, press, false, false, pal) {
                gfx.fill_rounded_rect(r, 6.0, bg);
            }
            if hov || press { pal.text_primary } else { pal.text_secondary }
        };
        if let Some(ic) = icon {
            let ix = if primary { r.x + 8.0 } else { r.x + 6.0 };
            if ic == theme::icons::CHECK {
                draw_ui_checkmark(gfx, Rect::new(ix + 1.0, r.y + (r.h - 10.0) * 0.5, 10.0, 10.0), txt_col, 1.5);
            } else {
                gfx.draw_text(ic, Rect::new(ix, r.y, 12.0, r.h), FontKey::Icon10, txt_col, TextAlign::Center);
            }
            let tx = if primary { r.x + 22.0 } else { r.x + 20.0 };
            gfx.draw_text(lbl, Rect::new(tx, r.y, r.w - (tx - r.x) - 6.0, r.h), FontKey::Ui115, txt_col, TextAlign::Left);
        } else {
            gfx.draw_text(lbl, r, FontKey::Ui115, txt_col, TextAlign::Center);
        }
        push_hit(app, r, act, CursorKind::Pointer, tip);
        rx -= w + 6.0;
    };

    if g.staged_count + g.modified_count + g.untracked_count > 0 && g.conflict_paths.is_empty() {
        push_right_btn("Commit", Some(theme::icons::CHECK), true, HitAction::StatusGitCommitModal, Some("Commit changes"));
    }
    if !g.conflict_paths.is_empty() {
        let lbl = format!("Resolve ({})", g.conflict_paths.len());
        push_right_btn(&lbl, None, true, HitAction::GitOpenConflictModal { repo_root: g.root.clone(), path: None }, Some("Resolve merge/rebase conflicts"));
    }
    if let Some(op) = g.operation {
        push_right_btn("Abort", None, false, HitAction::GitOperationAbort(g.root.clone()), Some("Abort active merge/rebase"));
        if !matches!(op, crate::git::GitInProgressOp::Merge) {
            push_right_btn("Skip", None, false, HitAction::GitOperationSkip(g.root.clone()), Some("Skip current commit"));
        }
        if g.conflict_paths.is_empty() {
            push_right_btn("Continue", Some(theme::icons::CHECK), true, HitAction::GitOperationContinue(g.root.clone()), Some("Continue merge/rebase"));
        }
    }
    if g.remote_web_url.is_some() || g.upstream.is_some() {
        let push_lbl = if g.ahead > 0 { format!("Push ↑{}", g.ahead) } else { "Push".to_string() };
        push_right_btn(&push_lbl, Some(theme::icons::UPLOAD), false, HitAction::StatusGitPush, Some("Push commits to remote"));
        let pull_lbl = if g.behind > 0 { format!("Pull ↓{}", g.behind) } else { "Pull".to_string() };
        push_right_btn(&pull_lbl, Some(theme::icons::DOWNLOAD), false, HitAction::StatusGitPull, Some("Pull latest changes from remote"));
    }
    if g.modified_count + g.untracked_count > 0 {
        push_right_btn("Stage all", Some(theme::icons::PLUS), false, HitAction::StatusGitStageAll, Some("Stage all repository changes"));
    }
    if g.staged_count > 0 {
        push_right_btn("Unstage all", Some(theme::icons::MINUS), false, HitAction::GitUnstagePaths(vec![g.root.clone()]), Some("Unstage all staged changes"));
    }
    if let Some(ref url) = g.remote_web_url {
        let lbl = format!("{} ↗", remote_host_label(url));
        push_right_btn(&lbl, None, false, HitAction::GitOpenRemote, Some("Open repository in browser"));
    }
    if g.remote_web_url.is_some() || g.upstream.is_some() {
        push_right_btn("Fetch", Some(theme::icons::SYNC), false, HitAction::StatusGitFetch, Some("Fetch remote updates"));
    }
    if total_changes > 0 || g.staged_count > 0 {
        push_right_btn("Stash", None, false, HitAction::GitStashPush, Some("Stash current changes"));
    }
    if g.stash_count > 0 {
        let lbl = format!("Pop ({})", g.stash_count);
        push_right_btn(&lbl, None, false, HitAction::GitStashPop, Some("Pop latest stash"));
    }

    if rx - lx > 40.0 {
        let mut status_bits: Vec<(String, Color)> = Vec::new();
        if g.staged_count > 0 {
            status_bits.push((format!("{} staged", g.staged_count), theme::ACCENT_GREEN));
        }
        if g.ahead > 0 {
            status_bits.push((format!("↑{}", g.ahead), theme::ACCENT_CYAN));
        }
        if g.behind > 0 {
            status_bits.push((format!("↓{}", g.behind), theme::ACCENT_AMBER));
        }
        for (txt, col) in status_bits {
            let tw = gfx.measure_text(&txt, FontKey::Ui11) + 4.0;
            if lx + tw > rx - 6.0 {
                break;
            }
            gfx.draw_text(&txt, Rect::new(lx, pill_y, tw, pill_h), FontKey::Ui11, col, TextAlign::Left);
            lx += tw + 8.0;
        }
    }
}

fn draw_diff_collapse_icon(gfx: &Renderer, r: Rect, collapsed: bool, color: Color) {
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    if collapsed {
        gfx.draw_round_line(cx - 3.6, cy - 2.0, cx, cy - 5.4, color, 1.35);
        gfx.draw_round_line(cx, cy - 5.4, cx + 3.6, cy - 2.0, color, 1.35);
        gfx.draw_round_line(cx - 3.6, cy + 2.0, cx, cy + 5.4, color, 1.35);
        gfx.draw_round_line(cx, cy + 5.4, cx + 3.6, cy + 2.0, color, 1.35);
    } else {
        gfx.draw_round_line(cx - 3.6, cy - 5.2, cx, cy - 1.8, color, 1.35);
        gfx.draw_round_line(cx, cy - 1.8, cx + 3.6, cy - 5.2, color, 1.35);
        gfx.draw_round_line(cx - 3.6, cy + 5.2, cx, cy + 1.8, color, 1.35);
        gfx.draw_round_line(cx, cy + 1.8, cx + 3.6, cy + 5.2, color, 1.35);
    }
}

fn draw_diff_unified_icon(gfx: &Renderer, r: Rect, color: Color) {
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    gfx.fill_rounded_rect(Rect::new(cx - 5.5, cy - 4.9, 11.0, 4.0), 1.5, color);
    gfx.stroke_rounded_rect(Rect::new(cx - 5.0, cy + 0.9, 10.0, 3.8), 1.4, color, 1.15);
}

fn draw_diff_split_icon(gfx: &Renderer, r: Rect, color: Color) {
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    gfx.stroke_rounded_rect(Rect::new(cx - 5.1, cy - 4.8, 3.8, 9.6), 1.4, color, 1.15);
    gfx.fill_rounded_rect(Rect::new(cx + 0.9, cy - 5.2, 4.2, 10.4), 1.5, color);
}

fn draw_git_tree_icon(gfx: &Renderer, r: Rect, color: Color) {
    let w = r.w;
    let h = r.h;
    let lx = r.x + w * 0.28;
    let rx = r.x + w * 0.72;
    let ty = r.y + h * 0.22;
    let my = r.y + h * 0.50;
    let by = r.y + h * 0.78;
    gfx.draw_round_line(lx, ty + 1.8, lx, by - 1.8, color, 1.15);
    gfx.stroke_polyline(&[(lx, by - 1.2), (rx, my), (rx, ty + 1.8)], color, 1.15);
    gfx.stroke_ellipse(lx, ty, 1.7, 1.7, color, 1.1);
    gfx.stroke_ellipse(lx, by, 1.7, 1.7, color, 1.1);
    gfx.stroke_ellipse(rx, ty, 1.7, 1.7, color, 1.1);
}

fn graph_lane_color(idx: usize) -> Color {
    match idx % 6 {
        0 => Color::rgb(0x3B, 0x9E, 0xFF),
        1 => Color::rgb(0xE8, 0x7A, 0x24),
        2 => Color::rgb(0x22, 0xC5, 0x5E),
        3 => Color::rgb(0xA8, 0x55, 0xF7),
        4 => Color::rgb(0xEC, 0x48, 0x99),
        _ => Color::rgb(0x06, 0xB6, 0xD4),
    }
}

fn author_avatar_color(name: &str) -> Color {
    let mut h: u32 = 2166136261;
    for b in name.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    match h % 6 {
        0 => Color::rgb(0x2E, 0x8B, 0x57),
        1 => Color::rgb(0x3B, 0x82, 0xF6),
        2 => Color::rgb(0xD9, 0x77, 0x06),
        3 => Color::rgb(0x8B, 0x5C, 0xF6),
        4 => Color::rgb(0xE1, 0x1D, 0x48),
        _ => Color::rgb(0x08, 0x91, 0xB2),
    }
}

fn author_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        let a = parts[0].chars().next().unwrap_or('?');
        let b = parts[1].chars().next().unwrap_or(' ');
        format!("{}{}", a.to_ascii_uppercase(), b.to_ascii_uppercase())
    } else if let Some(ch) = name.chars().next() {
        ch.to_ascii_uppercase().to_string()
    } else {
        "?".to_string()
    }
}

fn draw_dashed_hline(gfx: &Renderer, x0: f32, x1: f32, y: f32, color: Color) {
    let mut dx = x0;
    while dx + 1.5 < x1 {
        let end = (dx + 2.5).min(x1);
        gfx.draw_line(dx, y, end, y, color, 1.0);
        dx += 5.0;
    }
}

fn draw_graph_elbow(gfx: &Renderer, x0: f32, y0: f32, x1: f32, y1: f32, col: Color, top_to_node: bool) {
    if (x0 - x1).abs() < 0.5 {
        gfx.draw_round_line(x0, y0, x1, y1, col, 1.75);
        return;
    }
    let dir_x = if x1 > x0 { 1.0 } else { -1.0 };
    let r = 5.0_f32.min((x1 - x0).abs() * 0.45).min((y1 - y0).abs() * 0.45);
    if top_to_node {
        let p1 = (x0, y1 - r);
        let p2 = (x0 + dir_x * r * 0.5, y1 - r * 0.25);
        let p3 = (x0 + dir_x * r, y1);
        gfx.draw_round_line(x0, y0, p1.0, p1.1, col, 1.75);
        gfx.draw_round_line(p1.0, p1.1, p2.0, p2.1, col, 1.75);
        gfx.draw_round_line(p2.0, p2.1, p3.0, p3.1, col, 1.75);
        gfx.draw_round_line(p3.0, p3.1, x1, y1, col, 1.75);
    } else {
        let p1 = (x1 - dir_x * r, y0);
        let p2 = (x1 - dir_x * r * 0.25, y0 + r * 0.5);
        let p3 = (x1, y0 + r);
        gfx.draw_round_line(x0, y0, p1.0, p1.1, col, 1.75);
        gfx.draw_round_line(p1.0, p1.1, p2.0, p2.1, col, 1.75);
        gfx.draw_round_line(p2.0, p2.1, p3.0, p3.1, col, 1.75);
        gfx.draw_round_line(p3.0, p3.1, x1, y1, col, 1.75);
    }
}

fn zed_diff_line_height(kind: DiffLineKind, compact: bool) -> f32 {
    match kind {
        DiffLineKind::Hunk => if compact { 20.0 } else { 22.0 },
        _ => if compact { 16.5 } else { 18.0 },
    }
}

fn zed_diff_height(lines: &[DiffLine], compact: bool) -> f32 {
    let top_pad = if lines.first().is_some_and(|l| l.kind == DiffLineKind::Hunk) { 1.0_f32 } else { 4.0_f32 };
    let mut h = top_pad;
    for l in lines {
        h += zed_diff_line_height(l.kind, compact);
    }
    h + 4.0
}

fn zed_split_diff_height(rows: &[SplitDiffRow]) -> f32 {
    let top_pad = if matches!(rows.first(), Some(SplitDiffRow::Hunk(_))) { 1.0_f32 } else { 4.0_f32 };
    let mut h = top_pad;
    for r in rows {
        h += match r {
            SplitDiffRow::Hunk(_) => 22.0,
            SplitDiffRow::Meta(_) | SplitDiffRow::Pair { .. } => 18.0,
        };
    }
    h + 4.0
}

fn split_diff_path_parts(path: &str) -> (&str, &str) {
    if let Some(pos) = path.rfind(['/', '\\']) {
        (&path[..=pos], &path[pos + 1..])
    } else {
        ("", path)
    }
}

fn draw_diff_cell_block(
    gfx: &Renderer,
    gutter_x: f32,
    gutter_w: f32,
    code_x: f32,
    code_w: f32,
    ry: f32,
    lh: f32,
    kind: DiffLineKind,
    prev_kind: Option<DiffLineKind>,
    next_kind: Option<DiffLineKind>,
) {
    let (accent, fill_a, gut_a, edge_a) = match kind {
        DiffLineKind::Add => (theme::ACCENT_GREEN, 0.09, 0.055, 0.45),
        DiffLineKind::Del => (theme::ACCENT_RED, 0.10, 0.06, 0.45),
        _ => return,
    };
    gfx.fill_rect(Rect::new(code_x, ry, code_w, lh), accent.with_alpha(fill_a));
    gfx.fill_rect(Rect::new(gutter_x, ry, gutter_w, lh), accent.with_alpha(gut_a));
    gfx.fill_rect(Rect::new(code_x, ry, 2.5, lh), accent);

    let border_col = accent.with_alpha(edge_a);
    let edge_x = code_x + code_w - 0.5;
    gfx.draw_line(edge_x, ry, edge_x, ry + lh, border_col, 1.0);
    if prev_kind != Some(kind) {
        gfx.draw_line(code_x, ry + 0.5, code_x + code_w, ry + 0.5, border_col, 1.0);
    }
    if next_kind != Some(kind) {
        gfx.draw_line(code_x, ry + lh - 0.5, code_x + code_w, ry + lh - 0.5, border_col, 1.0);
    }
}

fn draw_diff_row_selection(
    app: &mut VelumApp,
    gfx: &Renderer,
    card_key: Option<&str>,
    row_idx: usize,
    side: DiffSelectionSide,
    hit_rect: Rect,
    text_x: f32,
    clip_right_x: f32,
    text: &str,
    pal: &Palette,
) {
    let Some(ckey) = card_key else {
        return;
    };
    if hit_rect.h > 0.0 && hit_rect.w > 0.0 {
        app.diff_line_hits.push(DiffLineHit {
            card_key: ckey.to_string(),
            row_idx,
            side,
            hit_rect,
            text_x,
            text: text.to_string(),
        });
    }
    let Some((sel_key, sel_side, (r0, c0), (r1, c1))) = app.diff_ordered_bounds() else {
        return;
    };
    if sel_key != ckey || sel_side != side || row_idx < r0 || row_idx > r1 {
        return;
    }
    let len_u16: u32 = text.chars().map(|c| c.len_utf16() as u32).sum();
    let s = if row_idx == r0 { (c0 as u32).min(len_u16) } else { 0 };
    let e = if row_idx == r1 { (c1 as u32).min(len_u16) } else { len_u16 };
    if s >= e && !(row_idx < r1 && r0 < r1) {
        return;
    }
    let (x0, x1) = if let Some(layout) = gfx.create_single_line_layout(text, FontKey::Mono11) {
        let sx = Renderer::caret_x_in_layout(&layout, s);
        let ex = if row_idx < r1 {
            Renderer::caret_x_in_layout(&layout, len_u16) + 8.0
        } else {
            Renderer::caret_x_in_layout(&layout, e)
        };
        (sx, ex)
    } else {
        (0.0, 4.0)
    };
    let rx0 = (text_x + x0).max(hit_rect.x);
    let rx1 = (text_x + x1).min(clip_right_x);
    if rx1 > rx0 || (row_idx < r1 && r0 < r1) {
        let rw = (rx1 - rx0).max(5.0).min((clip_right_x - rx0).max(0.0));
        if rw > 0.0 {
            gfx.fill_rect(Rect::new(rx0, hit_rect.y, rw, hit_rect.h), pal.selection_fill);
        }
    }
}

fn fmt_u32_stack<'a>(mut n: u32, buf: &'a mut [u8; 16]) -> &'a str {
    if n == 0 {
        return "0";
    }
    let mut pos = buf.len();
    while n > 0 && pos > 0 {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("0")
}

fn blend_color_over(bg: Color, fg: Color) -> Color {
    let a = fg.a.clamp(0.0, 1.0);
    Color {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

#[derive(Clone, Copy)]
struct DiffPatchCtx<'a> {
    repo_root: &'a PathBuf,
    path: &'a PathBuf,
    badge: crate::git::GitFileState,
    default_staged: bool,
    compact_hunk_btns: bool,
}

fn draw_zed_diff_rows(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    viewport: Rect,
    _corner_radius: f32,
    card_key: Option<&str>,
    lines: &[DiffLine],
    scroll_y: f32,
    compact: bool,
    patch_ctx: Option<DiffPatchCtx<'_>>,
    pal: &Palette,
) {
    let mask_r = rect.inset(1.0, 1.0);
    let vx0 = mask_r.x.max(viewport.x);
    let vy0 = mask_r.y.max(viewport.y);
    let vx1 = (mask_r.x + mask_r.w).min(viewport.x + viewport.w);
    let vy1 = (mask_r.y + mask_r.h).min(viewport.y + viewport.h);
    if vx1 <= vx0 || vy1 <= vy0 {
        return;
    }
    let vis_r = Rect::new(vx0, vy0, vx1 - vx0, vy1 - vy0);
    push_hit(app, vis_r, HitAction::DiffTextRegion, CursorKind::Text, None);

    let gutter_w = if compact { 32.0 } else { 64.0 };
    let gutter_bg = if pal.is_dark {
        Color::rgba(255, 255, 255, 0.015)
    } else {
        Color::rgba(0, 0, 0, 0.018)
    };
    let hunk_bg = if pal.is_dark {
        Color::rgba(96, 165, 250, 0.055)
    } else {
        Color::rgba(37, 99, 235, 0.05)
    };

    gfx.push_clip(vis_r);
    gfx.fill_rect(Rect::new(rect.x, rect.y, gutter_w, rect.h), gutter_bg);
    gfx.draw_line(
        rect.x + gutter_w,
        rect.y,
        rect.x + gutter_w,
        rect.y + rect.h,
        pal.border_row,
        1.0,
    );

    let code_x = rect.x + gutter_w;
    let code_w = (rect.w - gutter_w - 3.0).max(16.0);
    let top_pad = if lines.first().is_some_and(|l| l.kind == DiffLineKind::Hunk) { 1.0_f32 } else { 4.0_f32 };
    let mut ry = rect.y + top_pad - scroll_y;
    let mut num_buf = [0u8; 16];
    let mut cur_staged = patch_ctx.map(|c| c.default_staged).unwrap_or(false);
    let mut hunk_ords = [0usize; 2];

    for (idx, line) in lines.iter().enumerate() {
        let mut this_hunk_ord = 0usize;
        match line.kind {
            DiffLineKind::Meta => {
                if line.text == "Staged changes" {
                    cur_staged = true;
                } else if line.text == "Unstaged changes" {
                    cur_staged = false;
                }
            }
            DiffLineKind::Hunk => {
                let s = if cur_staged { 1 } else { 0 };
                this_hunk_ord = hunk_ords[s];
                hunk_ords[s] += 1;
            }
            _ => {}
        }

        let lh = zed_diff_line_height(line.kind, compact);
        if ry + lh < vis_r.y {
            ry += lh;
            continue;
        }
        if ry > vis_r.y + vis_r.h {
            break;
        }

        let prev_kind = if idx > 0 { Some(lines[idx - 1].kind) } else { None };
        let next_kind = lines.get(idx + 1).map(|l| l.kind);

        match line.kind {
            DiffLineKind::Hunk => {
                gfx.fill_rect(Rect::new(rect.x, ry, rect.w, lh), hunk_bg);
                if idx > 0 {
                    gfx.draw_line(rect.x, ry + 0.5, rect.x + rect.w, ry + 0.5, pal.border_row, 1.0);
                }
                gfx.draw_line(rect.x, ry + lh - 0.5, rect.x + rect.w, ry + lh - 0.5, pal.border_row, 1.0);
                gfx.draw_text(
                    "↕",
                    Rect::new(rect.x, ry, gutter_w - 2.0, lh),
                    FontKey::Mono11,
                    pal.text_dim,
                    TextAlign::Center,
                );
                let show_hunk_btns = patch_ctx
                    .filter(|c| c.badge != crate::git::GitFileState::Conflict && rect.w >= 170.0 && !line.text.starts_with("@@ Conflict #"));
                let btn_reserve = if let Some(ctx) = show_hunk_btns {
                    if cur_staged {
                        if ctx.compact_hunk_btns { 56.0 } else { 64.0 }
                    } else if ctx.compact_hunk_btns {
                        96.0
                    } else {
                        108.0
                    }
                } else {
                    0.0
                };
                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Unified,
                    Rect::new(code_x, ry, (code_w - btn_reserve).max(12.0), lh),
                    code_x + 8.0,
                    code_x + (code_w - btn_reserve - 2.0).max(10.0),
                    &line.text,
                    pal,
                );
                gfx.draw_text(
                    &line.text,
                    Rect::new(code_x + 8.0, ry, (code_w - 12.0 - btn_reserve).max(10.0), lh),
                    FontKey::Mono11,
                    pal.text_muted,
                    TextAlign::Left,
                );
                if let Some(ctx) = show_hunk_btns {
                    let bh = (lh - 4.0).max(14.0);
                    let by = ry + (lh - bh) * 0.5;
                    let hy0 = by.max(vis_r.y);
                    let hy1 = (by + bh).min(vis_r.y + vis_r.h);
                    let mut bx = rect.x + rect.w - 6.0;
                    if cur_staged {
                        let uw = if ctx.compact_hunk_btns { 50.0 } else { 56.0 };
                        let ur = Rect::new(bx - uw, by, uw, bh);
                        let uh = ui_hovered(app, ur);
                        let up = ui_pressed(app, ur);
                        gfx.fill_rounded_rect(ur, 4.0, if up { pal.bg_pressed } else if uh { pal.bg_selected } else { pal.bg_main });
                        gfx.stroke_rounded_rect(ur, 4.0, pal.border_subtle, 1.0);
                        gfx.draw_text("Unstage", ur, FontKey::Ui105Semi, if uh || up { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                        if hy1 > hy0 {
                            push_hit(
                                app,
                                Rect::new(ur.x, hy0, ur.w, hy1 - hy0),
                                HitAction::GitApplyDiffPatch {
                                    repo_root: ctx.repo_root.clone(),
                                    path: ctx.path.clone(),
                                    action: crate::git::DiffPatchAction {
                                        op: crate::git::DiffPatchOp::Unstage,
                                        from_staged_section: true,
                                        target: crate::git::DiffPatchTarget::Hunk { hunk_ordinal: this_hunk_ord },
                                    },
                                },
                                CursorKind::Pointer,
                                Some("Unstage this hunk"),
                            );
                        }
                    } else {
                        let dw = if ctx.compact_hunk_btns { 46.0 } else { 52.0 };
                        let dr = Rect::new(bx - dw, by, dw, bh);
                        let dh = ui_hovered(app, dr);
                        let dp = ui_pressed(app, dr);
                        gfx.fill_rounded_rect(dr, 4.0, if dp { pal.bg_pressed } else if dh { pal.bg_selected } else { pal.bg_main });
                        gfx.stroke_rounded_rect(dr, 4.0, pal.border_subtle, 1.0);
                        gfx.draw_text("Discard", dr, FontKey::Ui105Semi, if dh || dp { theme::ACCENT_RED } else { pal.text_dim }, TextAlign::Center);
                        if hy1 > hy0 {
                            push_hit(
                                app,
                                Rect::new(dr.x, hy0, dr.w, hy1 - hy0),
                                HitAction::GitApplyDiffPatch {
                                    repo_root: ctx.repo_root.clone(),
                                    path: ctx.path.clone(),
                                    action: crate::git::DiffPatchAction {
                                        op: crate::git::DiffPatchOp::Discard,
                                        from_staged_section: false,
                                        target: crate::git::DiffPatchTarget::Hunk { hunk_ordinal: this_hunk_ord },
                                    },
                                },
                                CursorKind::Pointer,
                                Some("Discard this hunk"),
                            );
                        }
                        bx -= dw + 4.0;
                        let sw = if ctx.compact_hunk_btns { 40.0 } else { 44.0 };
                        let sr = Rect::new(bx - sw, by, sw, bh);
                        let sh = ui_hovered(app, sr);
                        let sp = ui_pressed(app, sr);
                        gfx.fill_rounded_rect(sr, 4.0, if sp { pal.bg_pressed } else if sh { pal.bg_selected } else { pal.bg_main });
                        gfx.stroke_rounded_rect(sr, 4.0, pal.border_subtle, 1.0);
                        gfx.draw_text("Stage", sr, FontKey::Ui105Semi, if sh || sp { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                        if hy1 > hy0 {
                            push_hit(
                                app,
                                Rect::new(sr.x, hy0, sr.w, hy1 - hy0),
                                HitAction::GitApplyDiffPatch {
                                    repo_root: ctx.repo_root.clone(),
                                    path: ctx.path.clone(),
                                    action: crate::git::DiffPatchAction {
                                        op: crate::git::DiffPatchOp::Stage,
                                        from_staged_section: false,
                                        target: crate::git::DiffPatchTarget::Hunk { hunk_ordinal: this_hunk_ord },
                                    },
                                },
                                CursorKind::Pointer,
                                Some("Stage this hunk"),
                            );
                        }
                    }
                }
            }
            DiffLineKind::Add | DiffLineKind::Del | DiffLineKind::Context => {
                draw_diff_cell_block(
                    gfx,
                    rect.x,
                    gutter_w,
                    code_x,
                    code_w,
                    ry,
                    lh,
                    line.kind,
                    prev_kind,
                    next_kind,
                );

                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Unified,
                    Rect::new(code_x, ry, code_w, lh),
                    code_x + 17.0,
                    code_x + code_w - 2.0,
                    &line.text,
                    pal,
                );

                let (sign, sign_col, text_col) = match line.kind {
                    DiffLineKind::Add => ("+", theme::ACCENT_GREEN, pal.text_primary),
                    DiffLineKind::Del => ("-", theme::ACCENT_RED, pal.text_secondary),
                    _ => (" ", pal.text_dim, pal.text_body),
                };

                if compact {
                    let ln = line.new_line.or(line.old_line);
                    if let Some(n) = ln {
                        gfx.draw_text(
                            fmt_u32_stack(n, &mut num_buf),
                            Rect::new(rect.x + 2.0, ry, gutter_w - 7.0, lh),
                            FontKey::Mono11,
                            pal.text_dim,
                            TextAlign::Right,
                        );
                    }
                } else {
                    if let Some(o) = line.old_line {
                        gfx.draw_text(
                            fmt_u32_stack(o, &mut num_buf),
                            Rect::new(rect.x + 2.0, ry, 27.0, lh),
                            FontKey::Mono11,
                            if line.kind == DiffLineKind::Del { theme::ACCENT_RED.with_alpha(0.85) } else { pal.text_dim },
                            TextAlign::Right,
                        );
                    }
                    if let Some(n) = line.new_line {
                        gfx.draw_text(
                            fmt_u32_stack(n, &mut num_buf),
                            Rect::new(rect.x + 31.0, ry, 27.0, lh),
                            FontKey::Mono11,
                            if line.kind == DiffLineKind::Add { theme::ACCENT_GREEN.with_alpha(0.85) } else { pal.text_dim },
                            TextAlign::Right,
                        );
                    }
                }

                gfx.draw_text(
                    sign,
                    Rect::new(code_x + 5.0, ry, 10.0, lh),
                    FontKey::Mono11,
                    sign_col,
                    TextAlign::Center,
                );
                gfx.draw_text(
                    &line.text,
                    Rect::new(code_x + 17.0, ry, (code_w - 22.0).max(10.0), lh),
                    FontKey::Mono11,
                    text_col,
                    TextAlign::Left,
                );
            }
            DiffLineKind::Meta => {
                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Unified,
                    Rect::new(code_x, ry, code_w, lh),
                    code_x + 10.0,
                    code_x + code_w - 2.0,
                    &line.text,
                    pal,
                );
                gfx.draw_text(
                    &line.text,
                    Rect::new(code_x + 10.0, ry, (code_w - 16.0).max(10.0), lh),
                    FontKey::Mono11,
                    pal.text_dim,
                    TextAlign::Left,
                );
            }
        }
        ry += lh;
    }

    gfx.pop_clip();
}

fn draw_zed_split_diff_rows(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    viewport: Rect,
    _corner_radius: f32,
    card_key: Option<&str>,
    rows: &[SplitDiffRow],
    scroll_y: f32,
    patch_ctx: Option<DiffPatchCtx<'_>>,
    pal: &Palette,
) {
    let mask_r = rect.inset(1.0, 1.0);
    let vx0 = mask_r.x.max(viewport.x);
    let vy0 = mask_r.y.max(viewport.y);
    let vx1 = (mask_r.x + mask_r.w).min(viewport.x + viewport.w);
    let vy1 = (mask_r.y + mask_r.h).min(viewport.y + viewport.h);
    if vx1 <= vx0 || vy1 <= vy0 {
        return;
    }
    let vis_r = Rect::new(vx0, vy0, vx1 - vx0, vy1 - vy0);
    push_hit(app, vis_r, HitAction::DiffTextRegion, CursorKind::Text, None);

    let half_w = (rect.w * 0.5).floor().max(40.0);
    let right_x = rect.x + half_w;
    let right_w = (rect.w - half_w).max(40.0);
    let gutter_w = 38.0_f32.min((half_w * 0.25).max(24.0));
    let gutter_bg = if pal.is_dark {
        Color::rgba(255, 255, 255, 0.015)
    } else {
        Color::rgba(0, 0, 0, 0.018)
    };
    let hunk_bg = if pal.is_dark {
        Color::rgba(96, 165, 250, 0.055)
    } else {
        Color::rgba(37, 99, 235, 0.05)
    };
    let empty_bg = if pal.is_dark {
        Color::rgba(255, 255, 255, 0.018)
    } else {
        Color::rgba(0, 0, 0, 0.022)
    };

    gfx.push_clip(vis_r);
    gfx.fill_rect(Rect::new(rect.x, rect.y, gutter_w, rect.h), gutter_bg);
    gfx.draw_line(rect.x + gutter_w, rect.y, rect.x + gutter_w, rect.y + rect.h, pal.border_row, 1.0);
    gfx.fill_rect(Rect::new(right_x, rect.y, gutter_w, rect.h), gutter_bg);
    gfx.draw_line(right_x + gutter_w, rect.y, right_x + gutter_w, rect.y + rect.h, pal.border_row, 1.0);
    gfx.draw_line(right_x, rect.y, right_x, rect.y + rect.h, pal.border_subtle, 1.0);

    let l_code_x = rect.x + gutter_w;
    let l_code_w = (half_w - gutter_w - 2.0).max(12.0);
    let r_code_x = right_x + gutter_w;
    let r_code_w = (right_w - gutter_w - 3.0).max(12.0);
    let top_pad = if matches!(rows.first(), Some(SplitDiffRow::Hunk(_))) { 1.0_f32 } else { 4.0_f32 };
    let mut ry = rect.y + top_pad - scroll_y;
    let mut num_buf = [0u8; 16];
    let mut cur_staged = patch_ctx.map(|c| c.default_staged).unwrap_or(false);
    let mut hunk_ords = [0usize; 2];

    for (idx, row) in rows.iter().enumerate() {
        let mut this_hunk_ord = 0usize;
        match row {
            SplitDiffRow::Meta(m) => {
                if m == "Staged changes" {
                    cur_staged = true;
                } else if m == "Unstaged changes" {
                    cur_staged = false;
                }
            }
            SplitDiffRow::Hunk(_) => {
                let s = if cur_staged { 1 } else { 0 };
                this_hunk_ord = hunk_ords[s];
                hunk_ords[s] += 1;
            }
            SplitDiffRow::Pair { .. } => {}
        }

        let lh = match row {
            SplitDiffRow::Hunk(_) => 22.0,
            SplitDiffRow::Meta(_) | SplitDiffRow::Pair { .. } => 18.0,
        };
        if ry + lh < vis_r.y {
            ry += lh;
            continue;
        }
        if ry > vis_r.y + vis_r.h {
            break;
        }

        match row {
            SplitDiffRow::Hunk(hunk_text) => {
                gfx.fill_rect(Rect::new(rect.x, ry, rect.w, lh), hunk_bg);
                if idx > 0 {
                    gfx.draw_line(rect.x, ry + 0.5, rect.x + rect.w, ry + 0.5, pal.border_row, 1.0);
                }
                gfx.draw_line(rect.x, ry + lh - 0.5, rect.x + rect.w, ry + lh - 0.5, pal.border_row, 1.0);
                let show_hunk_btns = patch_ctx
                    .filter(|c| c.badge != crate::git::GitFileState::Conflict && rect.w >= 240.0 && !hunk_text.starts_with("@@ Conflict #"));
                let btn_reserve = if show_hunk_btns.is_some() {
                    if cur_staged { 64.0 } else { 108.0 }
                } else {
                    0.0
                };
                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Left,
                    Rect::new(l_code_x, ry, l_code_w, lh),
                    l_code_x + 8.0,
                    l_code_x + l_code_w - 2.0,
                    hunk_text,
                    pal,
                );
                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Right,
                    Rect::new(r_code_x, ry, (r_code_w - btn_reserve).max(12.0), lh),
                    r_code_x + 8.0,
                    r_code_x + (r_code_w - btn_reserve - 2.0).max(10.0),
                    hunk_text,
                    pal,
                );
                gfx.draw_text("↕", Rect::new(rect.x, ry, gutter_w - 2.0, lh), FontKey::Mono11, pal.text_dim, TextAlign::Center);
                gfx.draw_text(hunk_text, Rect::new(l_code_x + 8.0, ry, (l_code_w - 10.0).max(10.0), lh), FontKey::Mono11, pal.text_muted, TextAlign::Left);
                gfx.draw_text("↕", Rect::new(right_x, ry, gutter_w - 2.0, lh), FontKey::Mono11, pal.text_dim, TextAlign::Center);
                gfx.draw_text(hunk_text, Rect::new(r_code_x + 8.0, ry, (r_code_w - 10.0 - btn_reserve).max(10.0), lh), FontKey::Mono11, pal.text_muted, TextAlign::Left);

                if let Some(ctx) = show_hunk_btns {
                    let bh = (lh - 4.0).max(14.0);
                    let by = ry + (lh - bh) * 0.5;
                    let hy0 = by.max(vis_r.y);
                    let hy1 = (by + bh).min(vis_r.y + vis_r.h);
                    let mut bx = rect.x + rect.w - 6.0;
                    if cur_staged {
                        let uw = 56.0;
                        let ur = Rect::new(bx - uw, by, uw, bh);
                        let uh = ui_hovered(app, ur);
                        let up = ui_pressed(app, ur);
                        gfx.fill_rounded_rect(ur, 4.0, if up { pal.bg_pressed } else if uh { pal.bg_selected } else { pal.bg_main });
                        gfx.stroke_rounded_rect(ur, 4.0, pal.border_subtle, 1.0);
                        gfx.draw_text("Unstage", ur, FontKey::Ui105Semi, if uh || up { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                        if hy1 > hy0 {
                            push_hit(
                                app,
                                Rect::new(ur.x, hy0, ur.w, hy1 - hy0),
                                HitAction::GitApplyDiffPatch {
                                    repo_root: ctx.repo_root.clone(),
                                    path: ctx.path.clone(),
                                    action: crate::git::DiffPatchAction {
                                        op: crate::git::DiffPatchOp::Unstage,
                                        from_staged_section: true,
                                        target: crate::git::DiffPatchTarget::Hunk { hunk_ordinal: this_hunk_ord },
                                    },
                                },
                                CursorKind::Pointer,
                                Some("Unstage this hunk"),
                            );
                        }
                    } else {
                        let dw = 52.0;
                        let dr = Rect::new(bx - dw, by, dw, bh);
                        let dh = ui_hovered(app, dr);
                        let dp = ui_pressed(app, dr);
                        gfx.fill_rounded_rect(dr, 4.0, if dp { pal.bg_pressed } else if dh { pal.bg_selected } else { pal.bg_main });
                        gfx.stroke_rounded_rect(dr, 4.0, pal.border_subtle, 1.0);
                        gfx.draw_text("Discard", dr, FontKey::Ui105Semi, if dh || dp { theme::ACCENT_RED } else { pal.text_dim }, TextAlign::Center);
                        if hy1 > hy0 {
                            push_hit(
                                app,
                                Rect::new(dr.x, hy0, dr.w, hy1 - hy0),
                                HitAction::GitApplyDiffPatch {
                                    repo_root: ctx.repo_root.clone(),
                                    path: ctx.path.clone(),
                                    action: crate::git::DiffPatchAction {
                                        op: crate::git::DiffPatchOp::Discard,
                                        from_staged_section: false,
                                        target: crate::git::DiffPatchTarget::Hunk { hunk_ordinal: this_hunk_ord },
                                    },
                                },
                                CursorKind::Pointer,
                                Some("Discard this hunk"),
                            );
                        }
                        bx -= dw + 4.0;
                        let sw = 44.0;
                        let sr = Rect::new(bx - sw, by, sw, bh);
                        let sh = ui_hovered(app, sr);
                        let sp = ui_pressed(app, sr);
                        gfx.fill_rounded_rect(sr, 4.0, if sp { pal.bg_pressed } else if sh { pal.bg_selected } else { pal.bg_main });
                        gfx.stroke_rounded_rect(sr, 4.0, pal.border_subtle, 1.0);
                        gfx.draw_text("Stage", sr, FontKey::Ui105Semi, if sh || sp { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                        if hy1 > hy0 {
                            push_hit(
                                app,
                                Rect::new(sr.x, hy0, sr.w, hy1 - hy0),
                                HitAction::GitApplyDiffPatch {
                                    repo_root: ctx.repo_root.clone(),
                                    path: ctx.path.clone(),
                                    action: crate::git::DiffPatchAction {
                                        op: crate::git::DiffPatchOp::Stage,
                                        from_staged_section: false,
                                        target: crate::git::DiffPatchTarget::Hunk { hunk_ordinal: this_hunk_ord },
                                    },
                                },
                                CursorKind::Pointer,
                                Some("Stage this hunk"),
                            );
                        }
                    }
                }
            }
            SplitDiffRow::Meta(meta_text) => {
                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Left,
                    Rect::new(l_code_x, ry, l_code_w, lh),
                    l_code_x + 8.0,
                    l_code_x + l_code_w - 2.0,
                    meta_text,
                    pal,
                );
                draw_diff_row_selection(
                    app,
                    gfx,
                    card_key,
                    idx,
                    DiffSelectionSide::Right,
                    Rect::new(r_code_x, ry, r_code_w, lh),
                    r_code_x + 8.0,
                    r_code_x + r_code_w - 2.0,
                    meta_text,
                    pal,
                );
                gfx.draw_text(meta_text, Rect::new(l_code_x + 8.0, ry, (l_code_w - 10.0).max(10.0), lh), FontKey::Mono11, pal.text_dim, TextAlign::Left);
                gfx.draw_text(meta_text, Rect::new(r_code_x + 8.0, ry, (r_code_w - 10.0).max(10.0), lh), FontKey::Mono11, pal.text_dim, TextAlign::Left);
            }
            SplitDiffRow::Pair { left, right } => {
                let prev_l = if idx > 0 {
                    match &rows[idx - 1] {
                        SplitDiffRow::Pair { left: Some(c), .. } => Some(c.kind),
                        _ => None,
                    }
                } else {
                    None
                };
                let next_l = match rows.get(idx + 1) {
                    Some(SplitDiffRow::Pair { left: Some(c), .. }) => Some(c.kind),
                    _ => None,
                };
                let prev_r = if idx > 0 {
                    match &rows[idx - 1] {
                        SplitDiffRow::Pair { right: Some(c), .. } => Some(c.kind),
                        _ => None,
                    }
                } else {
                    None
                };
                let next_r = match rows.get(idx + 1) {
                    Some(SplitDiffRow::Pair { right: Some(c), .. }) => Some(c.kind),
                    _ => None,
                };

                if let Some(cell) = left {
                    draw_diff_cell_block(gfx, rect.x, gutter_w, l_code_x, l_code_w, ry, lh, cell.kind, prev_l, next_l);
                    draw_diff_row_selection(
                        app,
                        gfx,
                        card_key,
                        idx,
                        DiffSelectionSide::Left,
                        Rect::new(l_code_x, ry, l_code_w, lh),
                        l_code_x + 8.0,
                        l_code_x + l_code_w - 2.0,
                        &cell.text,
                        pal,
                    );
                    if let Some(n) = cell.old_line.or(cell.new_line) {
                        let nc = if cell.kind == DiffLineKind::Del { theme::ACCENT_RED.with_alpha(0.85) } else { pal.text_dim };
                        gfx.draw_text(fmt_u32_stack(n, &mut num_buf), Rect::new(rect.x + 2.0, ry, gutter_w - 6.0, lh), FontKey::Mono11, nc, TextAlign::Right);
                    }
                    let tc = if cell.kind == DiffLineKind::Del { pal.text_secondary } else { pal.text_body };
                    gfx.draw_text(&cell.text, Rect::new(l_code_x + 8.0, ry, (l_code_w - 12.0).max(8.0), lh), FontKey::Mono11, tc, TextAlign::Left);
                } else {
                    gfx.fill_rect(Rect::new(l_code_x, ry, (half_w - gutter_w).max(4.0), lh), empty_bg);
                }

                if let Some(cell) = right {
                    draw_diff_cell_block(gfx, right_x, gutter_w, r_code_x, r_code_w, ry, lh, cell.kind, prev_r, next_r);
                    draw_diff_row_selection(
                        app,
                        gfx,
                        card_key,
                        idx,
                        DiffSelectionSide::Right,
                        Rect::new(r_code_x, ry, r_code_w, lh),
                        r_code_x + 8.0,
                        r_code_x + r_code_w - 2.0,
                        &cell.text,
                        pal,
                    );
                    if let Some(n) = cell.new_line.or(cell.old_line) {
                        let nc = if cell.kind == DiffLineKind::Add { theme::ACCENT_GREEN.with_alpha(0.85) } else { pal.text_dim };
                        gfx.draw_text(fmt_u32_stack(n, &mut num_buf), Rect::new(right_x + 2.0, ry, gutter_w - 6.0, lh), FontKey::Mono11, nc, TextAlign::Right);
                    }
                    let tc = if cell.kind == DiffLineKind::Add { pal.text_primary } else { pal.text_body };
                    gfx.draw_text(&cell.text, Rect::new(r_code_x + 8.0, ry, (r_code_w - 12.0).max(8.0), lh), FontKey::Mono11, tc, TextAlign::Left);
                } else {
                    gfx.fill_rect(Rect::new(r_code_x, ry, (right_w - gutter_w - 1.0).max(4.0), lh), empty_bg);
                }
            }
        }

        ry += lh;
    }

    gfx.pop_clip();
}

fn diff_card_shell_color(hdr_hov: bool, pal: &Palette) -> Color {
    let raw = if hdr_hov {
        if pal.is_dark {
            Color::rgba(255, 255, 255, 0.072)
        } else {
            Color::rgba(0, 0, 0, 0.056)
        }
    } else if pal.is_dark {
        Color::rgba(255, 255, 255, 0.036)
    } else {
        Color::rgba(0, 0, 0, 0.028)
    };
    blend_color_over(pal.bg_main, raw)
}

fn draw_upside_down_diff_card(
    gfx: &Renderer,
    x: f32,
    y: f32,
    w: f32,
    diff_h: f32,
    is_col: bool,
    hdr_hov: bool,
    pal: &Palette,
) -> (Rect, Rect) {
    let hdr_h = 34.0;
    let card_h = if is_col { hdr_h } else { hdr_h + diff_h };
    let card_r = Rect::new(x, y, w, card_h);
    let shell_bg = diff_card_shell_color(hdr_hov, pal);
    gfx.fill_rounded_rect(card_r, 10.0, shell_bg);

    if is_col {
        gfx.stroke_rounded_rect(card_r, 10.0, pal.border_subtle, 1.0);
        return (card_r, Rect::new(x, y, w, hdr_h));
    }

    let inner_r = Rect::new(x, y + hdr_h, w, diff_h);
    let inner_rad = 10.0_f32.min(diff_h * 0.5).max(1.0);
    let code_bg = if pal.is_dark {
        Color::rgb(0x0D, 0x0E, 0x11)
    } else {
        Color::rgb(0xFF, 0xFF, 0xFF)
    };
    gfx.fill_rounded_rect(inner_r, inner_rad, code_bg);
    (card_r, inner_r)
}

fn finish_upside_down_diff_card(
    gfx: &Renderer,
    card_r: Rect,
    inner_r: Rect,
    is_col: bool,
    hdr_hov: bool,
    pal: &Palette,
) {
    if !is_col {
        let inner_rad = 10.0_f32.min(inner_r.h * 0.5).max(1.0);
        let top_mask = diff_card_shell_color(hdr_hov, pal);
        gfx.mask_split_rounded_corners(inner_r, inner_rad, top_mask, pal.bg_main);
        gfx.push_clip(Rect::new(inner_r.x + 0.5, inner_r.y - 0.5, (inner_r.w - 1.0).max(1.0), 11.0));
        gfx.stroke_rounded_rect(inner_r, inner_rad, pal.border_subtle, 1.0);
        gfx.pop_clip();
        gfx.stroke_rounded_rect(card_r, 10.0, pal.border_subtle, 1.0);
    }
}

fn draw_diff_path_label(
    gfx: &Renderer,
    x: f32,
    y: f32,
    max_w: f32,
    h: f32,
    rel_path: &str,
    pal: &Palette,
) {
    let (dir, name) = split_diff_path_parts(rel_path);
    let nw = gfx.measure_text(name, FontKey::Ui12).min(max_w);
    gfx.draw_text(name, Rect::new(x, y, nw, h), FontKey::Ui12, pal.text_primary, TextAlign::Left);
    let rem = max_w - nw - 6.0;
    if !dir.is_empty() && rem > 24.0 {
        gfx.draw_text(dir, Rect::new(x + nw + 6.0, y, rem, h), FontKey::Ui115, pal.text_dim, TextAlign::Left);
    }
}

fn draw_git_changes_diff(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    pane_idx: usize,
    pal: &Palette,
) {
    gfx.fill_rect(rect, pal.bg_main);
    if app.panes[pane_idx].git.is_none() {
        return;
    }
    let diffs = std::sync::Arc::clone(&app.panes[pane_idx].git_tree.working_diffs);
    let loading = app.panes[pane_idx].git_tree.working_diffs_loading;
    let diff_split = app.panes[pane_idx].git_tree.diff_split;
    let collapsed = app.panes[pane_idx].git_tree.working_collapsed.clone();
    let collapse_anim = app.panes[pane_idx].git_tree.collapse_anim.clone();

    if loading && diffs.is_empty() {
        gfx.draw_text("Loading working tree diff…", rect, FontKey::Ui12, pal.text_muted, TextAlign::Center);
        return;
    }
    if diffs.is_empty() {
        gfx.draw_text("Working tree is clean", rect, FontKey::Ui12, pal.text_muted, TextAlign::Center);
        return;
    }

    let pad = 16.0;
    let inner_w = (rect.w - pad * 2.0 - 10.0).max(180.0);
    let total_adds: usize = diffs.iter().map(|d| d.additions).sum();
    let total_dels: usize = diffs.iter().map(|d| d.deletions).sum();

    let mut anim_open: Vec<f32> = Vec::with_capacity(diffs.len());
    let mut full_heights: Vec<f32> = Vec::with_capacity(diffs.len());
    let mut total_h = 12.0 + 28.0;
    for f in diffs.iter() {
        let is_col = collapsed.contains(&f.path);
        let akey = format!("work:{}", f.rel_path);
        let open_t = collapse_anim
            .get(&akey)
            .map(|a| a.value)
            .unwrap_or(if is_col { 0.0 } else { 1.0 })
            .clamp(0.0, 1.0);
        anim_open.push(open_t);
        let full_dh = if open_t <= 0.004 && is_col {
            0.0
        } else if f.lines.is_empty() {
            30.0
        } else if diff_split {
            zed_split_diff_height(&f.split_rows)
        } else {
            zed_diff_height(&f.lines, false)
        };
        full_heights.push(full_dh);
        total_h += 34.0 + full_dh * open_t + 10.0;
    }
    total_h += 16.0;

    let max_scroll = (total_h - rect.h).max(0.0);
    app.panes[pane_idx].git_tree.working_max_scroll = max_scroll;
    app.panes[pane_idx].git_tree.working_target_scroll_y = app.panes[pane_idx].git_tree.working_target_scroll_y.clamp(0.0, max_scroll);
    app.panes[pane_idx].git_tree.working_scroll_y = app.panes[pane_idx].git_tree.working_scroll_y.clamp(0.0, max_scroll);
    let scroll_y = app.panes[pane_idx].git_tree.working_scroll_y;

    gfx.push_clip(rect);
    let lx = rect.x + pad;
    let mut y = rect.y + 12.0 - scroll_y;

    let summary_lbl = format!(
        "{} {} with uncommitted changes",
        diffs.len(),
        if diffs.len() == 1 { "file" } else { "files" }
    );
    let sw = gfx.measure_text(&summary_lbl, FontKey::Ui12) + 4.0;
    if y + 20.0 >= rect.y && y <= rect.y + rect.h {
        gfx.draw_text(&summary_lbl, Rect::new(lx + 2.0, y, sw, 20.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
        let mut sx = lx + sw + 10.0;
        if total_adds > 0 {
            let al = format!("+{total_adds}");
            let aw = gfx.measure_text(&al, FontKey::Mono11) + 4.0;
            gfx.draw_text(&al, Rect::new(sx, y, aw, 20.0), FontKey::Mono11, theme::ACCENT_GREEN, TextAlign::Left);
            sx += aw + 6.0;
        }
        if total_dels > 0 {
            let dl = format!("-{total_dels}");
            let dw = gfx.measure_text(&dl, FontKey::Mono11) + 4.0;
            gfx.draw_text(&dl, Rect::new(sx, y, dw, 20.0), FontKey::Mono11, theme::ACCENT_RED, TextAlign::Left);
        }
    }
    y += 28.0;

    for (idx, f) in diffs.iter().enumerate() {
        let open_t = anim_open[idx];
        let diff_h = full_heights[idx] * open_t;
        let show_body = diff_h >= 2.0;
        let card_h = if !show_body { 34.0 } else { 34.0 + diff_h };
        if y + card_h < rect.y {
            y += card_h + 10.0;
            continue;
        }
        if y > rect.y + rect.h {
            break;
        }

        let hdr_r = Rect::new(lx, y, inner_w, 34.0);
        let hdr_hov = ui_hovered(app, hdr_r);
        let (card_r, inner_r) = draw_upside_down_diff_card(gfx, lx, y, inner_w, diff_h, !show_body, hdr_hov, pal);

        let cx = lx + 14.0;
        let cy = y + 17.0;
        let (sa, ca) = (open_t * std::f32::consts::FRAC_PI_2).sin_cos();
        let rot = |dx: f32, dy: f32| (cx + dx * ca - dy * sa, cy + dx * sa + dy * ca);
        let p0 = rot(-1.5, -3.5);
        let p1 = rot(2.0, 0.0);
        let p2 = rot(-1.5, 3.5);
        gfx.draw_round_line(p0.0, p0.1, p1.0, p1.1, pal.text_muted, 1.2);
        gfx.draw_round_line(p1.0, p1.1, p2.0, p2.1, pal.text_muted, 1.2);

        gfx.draw_text(
            f.badge.short_badge(),
            Rect::new(lx + 25.0, y, 16.0, 34.0),
            FontKey::Mono11,
            git_state_color(f.badge),
            TextAlign::Center,
        );

        let repo_root_opt = app.panes[pane_idx].git.as_ref().map(|g| g.root.clone());
        let abs_path = f.path.clone();
        let ckey = format!("work:{}", f.rel_path);
        let sel_patch = app.diff_selection_patch_info(&ckey);
        let mut rx = lx + inner_w - 8.0;

        let hy0 = hdr_r.y.max(rect.y);
        let hy1 = (hdr_r.y + hdr_r.h).min(rect.y + rect.h);
        if hy1 > hy0 {
            push_hit(
                app,
                Rect::new(hdr_r.x, hy0, hdr_r.w, hy1 - hy0),
                HitAction::GitWorkingToggleFile(f.path.clone()),
                CursorKind::Pointer,
                Some("Collapse or expand file diff"),
            );
        }

        if f.badge == crate::git::GitFileState::Conflict {
            if let Some(ref rr) = repo_root_opt {
                for (lbl, ch) in [
                    ("Theirs", crate::git::ConflictChoice::Theirs),
                    ("Ours", crate::git::ConflictChoice::Ours),
                ] {
                    let bw = gfx.measure_text(lbl, FontKey::Ui11) + 12.0;
                    let br = Rect::new(rx - bw, y + 6.0, bw, 22.0);
                    let bh = ui_hovered(app, br);
                    let bp = ui_pressed(app, br);
                    gfx.fill_rounded_rect(br, 5.0, if bp { pal.bg_pressed } else if bh { pal.bg_selected } else { pal.bg_hover });
                    gfx.stroke_rounded_rect(br, 5.0, pal.border_subtle, 1.0);
                    gfx.draw_text(lbl, br, FontKey::Ui11, if bh || bp { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                    if hy1 > hy0 {
                        let by0 = br.y.max(rect.y);
                        let by1 = (br.y + br.h).min(rect.y + rect.h);
                        if by1 > by0 {
                            push_hit(
                                app,
                                Rect::new(br.x, by0, br.w, by1 - by0),
                                HitAction::GitResolveFileChoice {
                                    repo_root: rr.clone(),
                                    path: abs_path.clone(),
                                    choice: ch,
                                },
                                CursorKind::Pointer,
                                None,
                            );
                        }
                    }
                    rx -= bw + 4.0;
                }
                let rw = gfx.measure_text("Resolve…", FontKey::Ui11) + 14.0;
                let res_r = Rect::new(rx - rw, y + 6.0, rw, 22.0);
                let rh = ui_hovered(app, res_r);
                let rp = ui_pressed(app, res_r);
                let (bg, fg) = primary_btn_colors(rh, rp, pal);
                gfx.fill_rounded_rect(res_r, 5.0, bg);
                gfx.draw_text("Resolve…", res_r, FontKey::Ui11, fg, TextAlign::Center);
                if hy1 > hy0 {
                    let by0 = res_r.y.max(rect.y);
                    let by1 = (res_r.y + res_r.h).min(rect.y + rect.h);
                    if by1 > by0 {
                        push_hit(
                            app,
                            Rect::new(res_r.x, by0, res_r.w, by1 - by0),
                            HitAction::GitOpenConflictModal {
                                repo_root: rr.clone(),
                                path: Some(abs_path.clone()),
                            },
                            CursorKind::Pointer,
                            Some("Open conflict resolver"),
                        );
                    }
                }
                rx -= rw + 6.0;
            }
        } else {
            let disc_r = Rect::new(rx - 22.0, y + 6.0, 22.0, 22.0);
            let disc_hov = ui_hovered(app, disc_r);
            let disc_press = ui_pressed(app, disc_r);
            if let Some(bg) = interactive_bg(disc_hov, disc_press, false, true, pal) {
                gfx.fill_rounded_rect(disc_r, 5.0, bg);
            }
            gfx.draw_text(
                theme::icons::TRASH,
                disc_r,
                FontKey::Icon10,
                if disc_hov || disc_press { theme::ACCENT_RED } else { pal.text_dim },
                TextAlign::Center,
            );
            if hy1 > hy0 {
                let dy0 = disc_r.y.max(rect.y);
                let dy1 = (disc_r.y + disc_r.h).min(rect.y + rect.h);
                if dy1 > dy0 {
                    push_hit(
                        app,
                        Rect::new(disc_r.x, dy0, disc_r.w, dy1 - dy0),
                        HitAction::GitDiscardPaths(vec![abs_path.clone()]),
                        CursorKind::Pointer,
                        Some("Discard changes in this file"),
                    );
                }
            }
            rx -= 26.0;

            if f.is_staged {
                let uw = gfx.measure_text("Unstage", FontKey::Ui11) + 12.0;
                let ur = Rect::new(rx - uw, y + 6.0, uw, 22.0);
                let uh = ui_hovered(app, ur);
                let up = ui_pressed(app, ur);
                gfx.fill_rounded_rect(ur, 5.0, if up { pal.bg_pressed } else if uh { pal.bg_selected } else { pal.bg_hover });
                gfx.stroke_rounded_rect(ur, 5.0, pal.border_subtle, 1.0);
                gfx.draw_text("Unstage", ur, FontKey::Ui11, if uh || up { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                if hy1 > hy0 {
                    let uy0 = ur.y.max(rect.y);
                    let uy1 = (ur.y + ur.h).min(rect.y + rect.h);
                    if uy1 > uy0 {
                        push_hit(app, Rect::new(ur.x, uy0, ur.w, uy1 - uy0), HitAction::GitUnstagePaths(vec![abs_path.clone()]), CursorKind::Pointer, Some("Unstage this file"));
                    }
                }
                rx -= uw + 4.0;
            }
            if f.is_unstaged {
                let sw = gfx.measure_text("Stage", FontKey::Ui11) + 12.0;
                let sr = Rect::new(rx - sw, y + 6.0, sw, 22.0);
                let sh = ui_hovered(app, sr);
                let sp = ui_pressed(app, sr);
                gfx.fill_rounded_rect(sr, 5.0, if sp { pal.bg_pressed } else if sh { pal.bg_selected } else { pal.bg_hover });
                gfx.stroke_rounded_rect(sr, 5.0, pal.border_subtle, 1.0);
                gfx.draw_text("Stage", sr, FontKey::Ui11, if sh || sp { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
                if hy1 > hy0 {
                    let sy0 = sr.y.max(rect.y);
                    let sy1 = (sr.y + sr.h).min(rect.y + rect.h);
                    if sy1 > sy0 {
                        push_hit(app, Rect::new(sr.x, sy0, sr.w, sy1 - sy0), HitAction::GitStagePaths(vec![abs_path.clone()]), CursorKind::Pointer, Some("Stage this file"));
                    }
                }
                rx -= sw + 6.0;
            }
            if let Some((_, _, sel_staged, sel_count, _)) = sel_patch {
                let (lbl, op) = if sel_staged {
                    (format!("Unstage {sel_count} ln"), crate::git::DiffPatchOp::Unstage)
                } else {
                    (format!("Stage {sel_count} ln"), crate::git::DiffPatchOp::Stage)
                };
                let sw = gfx.measure_text(&lbl, FontKey::Ui11) + 12.0;
                if rx - sw > lx + 120.0 {
                    let sr = Rect::new(rx - sw, y + 6.0, sw, 22.0);
                    let sh = ui_hovered(app, sr);
                    let sp = ui_pressed(app, sr);
                    let (bg, fg) = primary_btn_colors(sh, sp, pal);
                    gfx.fill_rounded_rect(sr, 5.0, bg);
                    gfx.draw_text(&lbl, sr, FontKey::Ui11, fg, TextAlign::Center);
                    if hy1 > hy0 {
                        let sy0 = sr.y.max(rect.y);
                        let sy1 = (sr.y + sr.h).min(rect.y + rect.h);
                        if sy1 > sy0 {
                            push_hit(
                                app,
                                Rect::new(sr.x, sy0, sr.w, sy1 - sy0),
                                HitAction::GitApplySelectedDiffLines { card_key: ckey.clone(), op },
                                CursorKind::Pointer,
                                Some("Apply selected diff lines"),
                            );
                        }
                    }
                    rx -= sw + 6.0;
                }
                if !sel_staged {
                    let dl = format!("Discard {sel_count} ln");
                    let dw = gfx.measure_text(&dl, FontKey::Ui11) + 12.0;
                    if rx - dw > lx + 120.0 {
                        let dr = Rect::new(rx - dw, y + 6.0, dw, 22.0);
                        let dh = ui_hovered(app, dr);
                        let dp = ui_pressed(app, dr);
                        gfx.fill_rounded_rect(dr, 5.0, if dp { pal.bg_pressed } else if dh { pal.bg_selected } else { pal.bg_hover });
                        gfx.stroke_rounded_rect(dr, 5.0, pal.border_subtle, 1.0);
                        gfx.draw_text(&dl, dr, FontKey::Ui11, if dh || dp { theme::ACCENT_RED } else { pal.text_secondary }, TextAlign::Center);
                        if hy1 > hy0 {
                            let dy0 = dr.y.max(rect.y);
                            let dy1 = (dr.y + dr.h).min(rect.y + rect.h);
                            if dy1 > dy0 {
                                push_hit(
                                    app,
                                    Rect::new(dr.x, dy0, dr.w, dy1 - dy0),
                                    HitAction::GitApplySelectedDiffLines {
                                        card_key: ckey.clone(),
                                        op: crate::git::DiffPatchOp::Discard,
                                    },
                                    CursorKind::Pointer,
                                    Some("Discard selected diff lines"),
                                );
                            }
                        }
                        rx -= dw + 6.0;
                    }
                }
            }
        }

        if f.deletions > 0 {
            let dl = format!("-{}", f.deletions);
            let dw = gfx.measure_text(&dl, FontKey::Mono11) + 4.0;
            gfx.draw_text(&dl, Rect::new(rx - dw, y, dw, 34.0), FontKey::Mono11, theme::ACCENT_RED, TextAlign::Right);
            rx -= dw + 6.0;
        }
        if f.additions > 0 {
            let al = format!("+{}", f.additions);
            let aw = gfx.measure_text(&al, FontKey::Mono11) + 4.0;
            gfx.draw_text(&al, Rect::new(rx - aw, y, aw, 34.0), FontKey::Mono11, theme::ACCENT_GREEN, TextAlign::Right);
            rx -= aw + 8.0;
        }

        let staged_tag = if f.is_staged && f.is_unstaged {
            Some(("Partial", theme::ACCENT_AMBER))
        } else if f.is_staged {
            Some(("Staged", theme::ACCENT_GREEN))
        } else {
            None
        };
        if let Some((tag, tcol)) = staged_tag {
            let tw = gfx.measure_text(tag, FontKey::Ui105Semi) + 10.0;
            if rx - tw > lx + 120.0 {
                let tr = Rect::new(rx - tw, y + 8.5, tw, 17.0);
                gfx.fill_rounded_rect(tr, 4.0, tcol.with_alpha(0.14));
                gfx.draw_text(tag, tr, FontKey::Ui105Semi, tcol, TextAlign::Center);
                rx -= tw + 8.0;
            }
        }

        let path_x = lx + 44.0;
        let path_w = (rx - path_x - 4.0).max(20.0);
        draw_diff_path_label(gfx, path_x, y, path_w, 34.0, &f.rel_path, pal);

        if show_body {
            let clip_rad = (9.0_f32).min((inner_r.h * 0.5 - 1.0).max(1.0));
            let p_ctx = repo_root_opt.as_ref().map(|rr| DiffPatchCtx {
                repo_root: rr,
                path: &f.path,
                badge: f.badge,
                default_staged: f.is_staged && !f.is_unstaged,
                compact_hunk_btns: false,
            });
            if f.lines.is_empty() {
                gfx.draw_text(
                    if f.is_binary { "Binary file changed" } else { "No textual diff" },
                    inner_r,
                    FontKey::Ui115,
                    pal.text_dim,
                    TextAlign::Center,
                );
            } else if diff_split {
                draw_zed_split_diff_rows(app, gfx, inner_r, rect, clip_rad, Some(&ckey), &f.split_rows, 0.0, p_ctx, pal);
            } else {
                draw_zed_diff_rows(app, gfx, inner_r, rect, clip_rad, Some(&ckey), &f.lines, 0.0, false, p_ctx, pal);
            }
            finish_upside_down_diff_card(gfx, card_r, inner_r, false, hdr_hov, pal);
        }

        y += card_h + 10.0;
    }

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, rect, total_h, scroll_y, Some(ScrollTarget::GitWorkingDiff(pane_idx)), pal);
}

fn draw_git_refs_popup(
    app: &mut VelumApp,
    gfx: &Renderer,
    win: Rect,
    anchor: Rect,
    refs: &[GitRefBadge],
    pal: &Palette,
) {
    if refs.is_empty() {
        return;
    }
    let row_h = 28.0;
    let pad = 6.0;
    let labels: Vec<String> = refs.iter().map(zed_ref_label).collect();
    let max_lbl_w = labels
        .iter()
        .map(|l| gfx.measure_text(l, FontKey::Ui115))
        .fold(110.0_f32, f32::max);
    let menu_w = (max_lbl_w + 54.0).clamp(170.0, 290.0);
    let menu_h = pad * 2.0 + refs.len().min(10) as f32 * row_h;
    let mx = anchor.x.clamp(8.0, (win.w - menu_w - 8.0).max(8.0));
    let my = if anchor.y + anchor.h + 4.0 + menu_h <= win.h - 8.0 {
        anchor.y + anchor.h + 4.0
    } else {
        (anchor.y - menu_h - 4.0).max(8.0)
    };
    let menu_r = Rect::new(mx, my, menu_w, menu_h);

    push_hit(app, win, HitAction::MenuDismiss, CursorKind::Arrow, None);
    gfx.fill_rounded_rect(menu_r, 8.0, pal.bg_menu);
    gfx.stroke_rounded_rect(menu_r, 8.0, pal.border_menu, 1.0);
    push_hit(app, menu_r, HitAction::Noop, CursorKind::Arrow, None);

    let mut cy = menu_r.y + pad;
    for (rb, lbl) in refs.iter().take(10).zip(labels.iter()) {
        let rr = Rect::new(menu_r.x + 5.0, cy + 1.0, menu_r.w - 10.0, row_h - 2.0);
        let hov = menu_hovered(app, rr);
        if hov {
            gfx.fill_rounded_rect(rr, 5.0, pal.bg_hover);
        }
        draw_zed_ref_pill(gfx, rr.x + 4.0, rr.y + 4.0, 18.0, (rr.w - 58.0).max(24.0), lbl, rb.kind, true, pal);
        let kind_txt = match rb.kind {
            GitRefKind::Head => "HEAD",
            GitRefKind::Branch => "Local",
            GitRefKind::Remote => "Remote",
            GitRefKind::Tag => "Tag",
        };
        gfx.draw_text(
            kind_txt,
            Rect::new(rr.x + rr.w - 52.0, rr.y, 46.0, rr.h),
            FontKey::Ui11,
            pal.text_dim,
            TextAlign::Right,
        );
        push_hit(app, rr, HitAction::GitCopySha(rb.name.clone()), CursorKind::Pointer, Some("Copy ref name"));
        cy += row_h;
    }
}

fn zed_ref_label(rb: &GitRefBadge) -> String {
    match rb.kind {
        GitRefKind::Head => {
            if rb.name == "HEAD" {
                "HEAD".to_string()
            } else {
                format!("HEAD -> {}", rb.name)
            }
        }
        GitRefKind::Tag => format!("tag: {}", rb.name),
        GitRefKind::Branch | GitRefKind::Remote => rb.name.clone(),
    }
}

fn draw_git_author_avatar(
    app: &VelumApp,
    gfx: &Renderer,
    cx: f32,
    cy: f32,
    radius: f32,
    author: &str,
    email: &str,
) {
    let key = crate::git::author_avatar_key(email, author);
    if let Some(bmp) = app.git_avatars.get(&key) {
        let d = radius * 2.0;
        gfx.draw_bitmap(bmp, Rect::new(cx - radius, cy - radius, d, d), 1.0);
        return;
    }
    gfx.fill_ellipse(cx, cy, radius, radius, author_avatar_color(author).with_alpha(0.88));
    let ini = author_initials(author);
    let txt = if radius >= 10.0 {
        ini.as_str()
    } else {
        let end = ini.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
        &ini[..end]
    };
    let fk = if radius >= 10.0 { FontKey::Ui11 } else { FontKey::Ui105Semi };
    gfx.draw_text(
        txt,
        Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0),
        fk,
        Color::rgb(255, 255, 255),
        TextAlign::Center,
    );
}

fn draw_git_tree_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let (raw_split_w, active_drag) = {
        let t = &app.panes[pane_idx].git_tree;
        (t.graph_split_w, t.drag_resize.map(|d| d.0))
    };

    let min_left = 72.0;
    let max_left = (rect.w - 200.0).max(min_left);
    let default_left = (rect.w * 0.46).clamp(240.0, 560.0);
    let split_w = if raw_split_w > 1.0 { raw_split_w } else { default_left }.clamp(min_left, max_left);

    let graph_r = Rect::new(rect.x, rect.y, split_w, rect.h);
    let diff_r = Rect::new(rect.x + split_w, rect.y, (rect.w - split_w).max(160.0), rect.h);
    app.panes[pane_idx].git_tree.graph_rect = graph_r;
    app.panes[pane_idx].git_tree.diff_rect = diff_r;

    draw_git_tree_graph_list(app, gfx, graph_r, pane_idx, pal);
    draw_git_tree_commit_diff(app, gfx, diff_r, pane_idx, pal);

    let div_hit = Rect::new(diff_r.x - 3.5, diff_r.y, 7.0, diff_r.h);
    let div_active = active_drag == Some(GitTreeResizeKind::GraphSplit) || ui_hovered(app, div_hit);
    gfx.draw_line(
        diff_r.x,
        diff_r.y,
        diff_r.x,
        diff_r.y + diff_r.h,
        if div_active { pal.border_focus } else { pal.border_subtle },
        if div_active { 1.5 } else { 1.0 },
    );
    push_hit(app, div_hit, HitAction::GitTreeResize(GitTreeResizeKind::GraphSplit), CursorKind::ResizeEW, Some("Drag to resize Git Graph"));
}

fn draw_zed_ref_pill(
    gfx: &Renderer,
    x: f32,
    y: f32,
    h: f32,
    max_w: f32,
    name: &str,
    kind: GitRefKind,
    show_icon: bool,
    pal: &Palette,
) -> f32 {
    let text_w = gfx.measure_text(name, FontKey::Ui11);
    let icon_w = if show_icon { 14.0 } else { 0.0 };
    let w = (text_w + icon_w + 12.0).min(148.0).min(max_w.max(24.0));
    let r = Rect::new(x, y, w, h);
    let (bg, border, fg) = match kind {
        GitRefKind::Head => (
            Color::rgb(0x3B, 0x9E, 0xFF).with_alpha(0.14),
            Color::rgb(0x3B, 0x9E, 0xFF).with_alpha(0.45),
            if pal.is_dark { Color::rgb(0xE2, 0xEE, 0xFF) } else { Color::rgb(0x1E, 0x40, 0xAF) },
        ),
        GitRefKind::Tag => (
            if pal.is_dark { Color::rgba(59, 130, 246, 0.10) } else { Color::rgba(59, 130, 246, 0.08) },
            Color::rgb(0x3B, 0x9E, 0xFF).with_alpha(0.38),
            if pal.is_dark { Color::rgb(0x93, 0xC5, 0xFD) } else { pal.text_primary },
        ),
        GitRefKind::Branch => (
            theme::ACCENT_GREEN.with_alpha(0.11),
            theme::ACCENT_GREEN.with_alpha(0.38),
            theme::ACCENT_GREEN,
        ),
        GitRefKind::Remote => (
            pal.bg_hover,
            pal.border_subtle,
            pal.text_secondary,
        ),
    };
    gfx.fill_rounded_rect(r, 4.0, bg);
    gfx.stroke_rounded_rect(r, 4.0, border, 1.0);
    gfx.push_clip(r);
    if show_icon {
        if kind == GitRefKind::Head {
            let cx = r.x + 8.5;
            let cy = r.y + r.h * 0.5;
            let col = Color::rgb(0x6C, 0xB8, 0xFF);
            gfx.draw_round_line(cx - 3.0, cy, cx - 0.8, cy + 2.2, col, 1.2);
            gfx.draw_round_line(cx - 0.8, cy + 2.2, cx + 3.2, cy - 2.2, col, 1.2);
        } else {
            draw_git_branch_icon(gfx, Rect::new(r.x + 5.0, r.y + (r.h - 10.0) * 0.5, 10.0, 10.0), fg);
        }
        gfx.draw_text(
            name,
            Rect::new(r.x + 17.0, r.y, (r.w - 21.0).max(10.0), r.h),
            FontKey::Ui11,
            fg,
            TextAlign::Left,
        );
    } else {
        gfx.draw_text(name, r, FontKey::Ui11, fg, TextAlign::Center);
    }
    gfx.pop_clip();
    w
}

fn draw_git_tree_graph_list(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    pane_idx: usize,
    pal: &Palette,
) {
    let (loading, entries_len, max_lanes, selected_sha, col_refs_w, col_graph_w, col_date_w, col_author_w, col_commit_w, active_drag) = {
        let t = &app.panes[pane_idx].git_tree;
        (
            t.loading_history,
            t.entries.len(),
            t.max_lanes,
            t.selected_sha.clone(),
            t.col_refs_w,
            t.col_graph_w,
            t.col_date_w,
            t.col_author_w,
            t.col_commit_w,
            t.drag_resize.map(|d| d.0),
        )
    };

    if loading && entries_len == 0 {
        gfx.draw_text("Loading commit tree...", rect, FontKey::Ui12, pal.text_dim, TextAlign::Center);
        return;
    }
    if entries_len == 0 {
        gfx.draw_text("No commits found", rect, FontKey::Ui12, pal.text_dim, TextAlign::Center);
        return;
    }

    let hdr_h = 26.0;
    let row_h = 27.0;
    let x_pad = 10.0;
    let usable = (rect.w - x_pad * 2.0 - 6.0).max(36.0);

    let lanes_vis = max_lanes.clamp(1, 10);
    let min_graph_w = (lanes_vis as f32 * 10.0 + 18.0).clamp(36.0, 96.0);
    let w_graph = col_graph_w
        .clamp(min_graph_w.min(usable), (usable * 0.48).max(min_graph_w.min(usable)))
        .min(usable);
    let mut rem = (usable - w_graph).max(0.0);

    let mut w_date = 0.0;
    let mut w_author = 0.0;
    let mut w_refs = 0.0;
    let mut w_commit = 0.0;

    let try_date = col_date_w.clamp(76.0, 190.0);
    if rem >= try_date + 390.0 {
        w_date = try_date;
        rem -= w_date;
    }
    let try_author = col_author_w.clamp(64.0, 180.0);
    if rem >= try_author + 280.0 {
        w_author = try_author;
        rem -= w_author;
    }
    let try_refs = col_refs_w.clamp(64.0, 260.0);
    if rem >= try_refs + 165.0 {
        w_refs = try_refs;
        rem -= w_refs;
    }
    let try_commit = col_commit_w.clamp(52.0, 120.0);
    if rem >= try_commit + 95.0 {
        w_commit = try_commit;
        rem -= w_commit;
    }
    let w_desc = if rem >= 56.0 { rem } else { 0.0 };

    gfx.draw_line(rect.x, rect.y + hdr_h - 0.5, rect.x + rect.w, rect.y + hdr_h - 0.5, pal.border_subtle, 1.0);
    let mut hx = rect.x + x_pad;
    let mut draw_div = |x: f32, kind: GitTreeResizeKind| {
        let dr = Rect::new(x - 4.0, rect.y, 8.0, hdr_h);
        let act = active_drag == Some(kind) || ui_hovered(app, dr);
        gfx.draw_line(
            x,
            rect.y + 5.0,
            x,
            rect.y + hdr_h - 5.0,
            if act { pal.border_focus } else { pal.border_row },
            if act { 1.5 } else { 1.0 },
        );
        push_hit(app, dr, HitAction::GitTreeResize(kind), CursorKind::ResizeEW, None);
    };

    if w_refs > 0.0 {
        gfx.draw_text("Refs", Rect::new(hx, rect.y, (w_refs - 8.0).max(10.0), hdr_h), FontKey::Ui11, pal.text_dim, TextAlign::Left);
        hx += w_refs;
        draw_div(hx - 2.0, GitTreeResizeKind::ColRefs);
    }
    if w_graph > 40.0 {
        gfx.draw_text("Graph", Rect::new(hx + 2.0, rect.y, (w_graph - 8.0).max(10.0), hdr_h), FontKey::Ui11, pal.text_dim, TextAlign::Left);
    }
    hx += w_graph;
    if w_desc > 0.0 {
        draw_div(hx - 2.0, GitTreeResizeKind::ColGraph);
        gfx.draw_text("Description", Rect::new(hx + 2.0, rect.y, (w_desc - 8.0).max(10.0), hdr_h), FontKey::Ui11, pal.text_dim, TextAlign::Left);
        hx += w_desc;
    }

    if w_date > 0.0 {
        draw_div(hx - 2.0, GitTreeResizeKind::ColDate);
        gfx.draw_text("Date", Rect::new(hx + 2.0, rect.y, (w_date - 8.0).max(10.0), hdr_h), FontKey::Ui11, pal.text_dim, TextAlign::Left);
        hx += w_date;
    }
    if w_author > 0.0 {
        draw_div(hx - 2.0, GitTreeResizeKind::ColAuthor);
        gfx.draw_text("Author", Rect::new(hx + 2.0, rect.y, (w_author - 8.0).max(10.0), hdr_h), FontKey::Ui11, pal.text_dim, TextAlign::Left);
        hx += w_author;
    }
    if w_commit > 0.0 {
        draw_div(hx - 2.0, GitTreeResizeKind::ColCommit);
        gfx.draw_text("Commit", Rect::new(hx + 2.0, rect.y, (w_commit - 6.0).max(10.0), hdr_h), FontKey::Ui11, pal.text_dim, TextAlign::Left);
    }

    let body = Rect::new(rect.x, rect.y + hdr_h, rect.w, (rect.h - hdr_h).max(20.0));
    let total_h = entries_len as f32 * row_h + 6.0;
    let max_scroll = (total_h - body.h).max(0.0);
    app.panes[pane_idx].git_tree.graph_max_scroll = max_scroll;
    app.panes[pane_idx].git_tree.graph_target_scroll_y = app.panes[pane_idx].git_tree.graph_target_scroll_y.clamp(0.0, max_scroll);
    app.panes[pane_idx].git_tree.graph_scroll_y = app.panes[pane_idx].git_tree.graph_scroll_y.clamp(0.0, max_scroll);
    let scroll_y = app.panes[pane_idx].git_tree.graph_scroll_y;

    let pad_l = 10.0;
    let pad_r = 10.0;
    let graph_span = (w_graph - pad_l - pad_r).max(0.0);
    let lane_step = if lanes_vis <= 1 {
        0.0
    } else {
        (graph_span / (lanes_vis - 1) as f32).clamp(4.0, 14.0)
    };
    let graph_x0 = rect.x + x_pad + w_refs;
    let lane_x = |lane: usize| -> f32 {
        if lanes_vis <= 1 {
            graph_x0 + (w_graph * 0.35).clamp(8.0, 16.0)
        } else {
            let max_idx = lanes_vis.saturating_sub(1);
            graph_x0 + pad_l + (lane.min(max_idx) as f32) * lane_step
        }
    };

    gfx.push_clip(body);
    let first_idx = (((scroll_y - 2.0).max(0.0) / row_h).floor() as usize).min(entries_len);
    let entries_slice = std::mem::take(&mut app.panes[pane_idx].git_tree.entries);
    let mut y = body.y + 2.0 - scroll_y + first_idx as f32 * row_h;
    for entry in &entries_slice[first_idx..] {
        if y > body.y + body.h {
            break;
        }

        let row_r = Rect::new(rect.x, y, rect.w, row_h);
        let is_sel = selected_sha.as_ref() == Some(&entry.full_sha);
        let is_hov = ui_hovered(app, row_r);
        let is_press = ui_pressed(app, row_r);
        if is_sel {
            gfx.fill_rect(row_r, pal.bg_selected);
        } else if is_press {
            gfx.fill_rect(row_r, pal.bg_pressed);
        } else if is_hov {
            gfx.fill_rect(row_r, pal.bg_hover);
        }

        let cy = y + row_h * 0.5;
        let top_y = y;
        let bot_y = y + row_h;
        let nx = lane_x(entry.lane);
        let ncol = graph_lane_color(entry.color_idx);

        let mut refs_hit: Option<(Rect, Vec<GitRefBadge>)> = None;
        if w_refs > 0.0 && !entry.refs.is_empty() {
            let rx0 = rect.x + x_pad;
            let first = &entry.refs[0];
            let label = zed_ref_label(first);
            let has_extra = entry.refs.len() > 1;
            let max_pill_w = if has_extra { w_refs - 32.0 } else { w_refs - 8.0 };
            let pill_cap = max_pill_w.max(24.0);
            let pr = Rect::new(rx0, y + 4.5, pill_cap, 18.0);
            let pw = draw_zed_ref_pill(gfx, pr.x, pr.y, pr.h, pill_cap, &label, first.kind, true, pal);
            let mut end_x = pr.x + pw + 4.0;
            if has_extra {
                let extra = format!("+{}", entry.refs.len() - 1);
                let ew = (gfx.measure_text(&extra, FontKey::Ui105Semi) + 10.0).min(26.0);
                let er = Rect::new(end_x, pr.y, ew, 18.0);
                let e_hov = ui_hovered(app, er);
                gfx.fill_rounded_rect(er, 4.0, if e_hov { pal.bg_selected } else { pal.bg_hover });
                gfx.stroke_rounded_rect(er, 4.0, if e_hov { pal.border_focus } else { pal.border_subtle }, 1.0);
                gfx.draw_text(&extra, er, FontKey::Ui105Semi, pal.text_primary, TextAlign::Center);
                refs_hit = Some((Rect::new(pr.x, pr.y, (er.x + er.w) - pr.x, 18.0), entry.refs.clone()));
                end_x = er.x + er.w + 4.0;
            }
            if end_x < nx - 6.0 {
                draw_dashed_hline(gfx, end_x, nx - 5.5, cy, ncol.with_alpha(0.45));
            }
        }

        for &(lane, cidx) in &entry.pass_lanes {
            let lx = lane_x(lane);
            gfx.draw_round_line(lx, top_y, lx, bot_y, graph_lane_color(cidx), 1.75);
        }
        for edge in &entry.in_edges {
            let fx = lane_x(edge.from_lane);
            let tx = lane_x(edge.to_lane);
            draw_graph_elbow(gfx, fx, top_y, tx, cy, graph_lane_color(edge.color_idx), true);
        }
        for edge in &entry.out_edges {
            let fx = lane_x(edge.from_lane);
            let tx = lane_x(edge.to_lane);
            draw_graph_elbow(gfx, fx, cy, tx, bot_y, graph_lane_color(edge.color_idx), false);
        }

        gfx.fill_ellipse(nx, cy, 3.6, 3.6, ncol);
        if is_sel {
            gfx.stroke_ellipse(nx, cy, 5.5, 5.5, ncol.with_alpha(0.45), 1.1);
        }

        let mut cx = graph_x0 + w_graph;
        if w_desc > 0.0 {
            gfx.draw_text(
                &entry.subject,
                Rect::new(cx, y, (w_desc - 10.0).max(20.0), row_h),
                FontKey::Ui12,
                if is_sel { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            cx += w_desc;
        }

        if w_date > 0.0 {
            let dt = if entry.date_fmt.is_empty() { &entry.rel_time } else { &entry.date_fmt };
            gfx.draw_text(
                dt,
                Rect::new(cx, y, (w_date - 8.0).max(20.0), row_h),
                FontKey::Ui115,
                pal.text_muted,
                TextAlign::Left,
            );
            cx += w_date;
        }

        if w_author > 0.0 {
            let av_r = 7.5;
            let av_cx = cx + av_r;
            draw_git_author_avatar(app, gfx, av_cx, cy, av_r, &entry.author, &entry.email);
            gfx.draw_text(
                &entry.author,
                Rect::new(cx + 20.0, y, (w_author - 26.0).max(16.0), row_h),
                FontKey::Ui115,
                if is_sel { pal.text_primary } else { pal.text_secondary },
                TextAlign::Left,
            );
            cx += w_author;
        }

        if w_commit > 0.0 {
            gfx.draw_text(
                &entry.short_sha,
                Rect::new(cx, y, w_commit, row_h),
                FontKey::Mono11,
                if is_sel { pal.text_primary } else { pal.text_muted },
                TextAlign::Left,
            );
        }

        let cy0 = row_r.y.max(body.y);
        let cy1 = (row_r.y + row_r.h).min(body.y + body.h);
        if cy1 > cy0 {
            push_hit(
                app,
                Rect::new(row_r.x, cy0, row_r.w, cy1 - cy0),
                HitAction::GitTreeSelectCommit(entry.full_sha.clone()),
                CursorKind::Pointer,
                Some("Click to view commit changes"),
            );
            if let Some((rr, all_refs)) = refs_hit {
                let ry0 = rr.y.max(body.y);
                let ry1 = (rr.y + rr.h).min(body.y + body.h);
                if ry1 > ry0 {
                    push_hit(
                        app,
                        Rect::new(rr.x, ry0, rr.w, ry1 - ry0),
                        HitAction::GitTreeShowRefs { anchor: rr, refs: all_refs },
                        CursorKind::Pointer,
                        Some("Show all refs on this commit"),
                    );
                }
            }
        }

        y += row_h;
    }
    app.panes[pane_idx].git_tree.entries = entries_slice;

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, body, total_h, scroll_y, Some(ScrollTarget::GitGraph(pane_idx)), pal);
}

fn draw_git_tree_commit_diff(
    app: &mut VelumApp,
    gfx: &Renderer,
    rect: Rect,
    pane_idx: usize,
    pal: &Palette,
) {
    let (detail_opt, loading, collapsed, remote_url) = {
        let pane = &app.panes[pane_idx];
        let sel = pane.git_tree.selected_sha.as_ref();
        let detail = sel.and_then(|s| pane.git_tree.details_cache.get(s).cloned());
        let remote = pane.git.as_ref().and_then(|g| g.remote_web_url.clone());
        (detail, pane.git_tree.loading_detail, pane.git_tree.collapsed_files.clone(), remote)
    };

    let Some(detail) = detail_opt else {
        let msg = if loading { "Loading commit changes..." } else { "Select a commit to view changes" };
        gfx.draw_text(msg, rect, FontKey::Ui12, pal.text_dim, TextAlign::Center);
        return;
    };

    let pad = 16.0;
    let inner_w = (rect.w - pad * 2.0 - 8.0).max(120.0);

    let body_lines: Vec<&str> = if detail.body.is_empty() {
        Vec::new()
    } else {
        detail.body.lines().take(5).collect()
    };
    let mut header_h = 72.0;
    if !detail.refs.is_empty() {
        header_h += 24.0;
    }
    if !body_lines.is_empty() {
        header_h += body_lines.len() as f32 * 16.0 + 6.0;
    }

    let diff_split = app.panes[pane_idx].git_tree.diff_split;
    let collapse_anim = app.panes[pane_idx].git_tree.collapse_anim.clone();
    let mut anim_open: Vec<f32> = Vec::with_capacity(detail.files.len());
    let mut full_heights: Vec<f32> = Vec::with_capacity(detail.files.len());
    let mut total_h = 14.0 + header_h + 12.0;
    for f in &detail.files {
        let is_col = collapsed.contains(&f.path);
        let akey = format!("commit:{}\0{}", detail.full_sha, f.path);
        let open_t = collapse_anim
            .get(&akey)
            .map(|a| a.value)
            .unwrap_or(if is_col { 0.0 } else { 1.0 })
            .clamp(0.0, 1.0);
        anim_open.push(open_t);
        let full_dh = if open_t <= 0.004 && is_col {
            0.0
        } else if f.lines.is_empty() {
            30.0
        } else if diff_split {
            zed_split_diff_height(&f.split_rows)
        } else {
            zed_diff_height(&f.lines, false)
        };
        full_heights.push(full_dh);
        total_h += 34.0 + full_dh * open_t + 10.0;
    }
    total_h += 16.0;

    let max_scroll = (total_h - rect.h).max(0.0);
    app.panes[pane_idx].git_tree.diff_max_scroll = max_scroll;
    app.panes[pane_idx].git_tree.diff_target_scroll_y = app.panes[pane_idx].git_tree.diff_target_scroll_y.clamp(0.0, max_scroll);
    app.panes[pane_idx].git_tree.diff_scroll_y = app.panes[pane_idx].git_tree.diff_scroll_y.clamp(0.0, max_scroll);
    let scroll_y = app.panes[pane_idx].git_tree.diff_scroll_y;

    gfx.push_clip(rect);
    let mut y = rect.y + 14.0 - scroll_y;
    let lx = rect.x + pad;

    if !detail.refs.is_empty() {
        let mut rx = lx;
        let max_rx = lx + inner_w;
        for rb in detail.refs.iter().take(4) {
            let rem_w = max_rx - rx;
            if rem_w < 32.0 {
                break;
            }
            let lbl = zed_ref_label(rb);
            let pw = draw_zed_ref_pill(gfx, rx, y, 18.0, rem_w, &lbl, rb.kind, true, pal);
            rx += pw + 6.0;
        }
        y += 24.0;
    }

    gfx.draw_text(&detail.subject, Rect::new(lx, y, inner_w, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
    y += 26.0;

    if !body_lines.is_empty() {
        for bl in &body_lines {
            gfx.draw_text(bl, Rect::new(lx, y, inner_w, 16.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            y += 16.0;
        }
        y += 6.0;
    }

    let meta_y = y;
    let mut mx = lx;
    let sha_w = gfx.measure_text(&detail.short_sha, FontKey::Mono11) + 16.0;
    let sha_r = Rect::new(mx, meta_y, sha_w, 20.0);
    let sha_hov = ui_hovered(app, sha_r);
    let sha_press = ui_pressed(app, sha_r);
    gfx.fill_rounded_rect(sha_r, 4.0, if sha_press { pal.bg_pressed } else if sha_hov { pal.bg_selected } else { pal.bg_hover });
    gfx.draw_text(&detail.short_sha, sha_r, FontKey::Mono11, pal.text_primary, TextAlign::Center);
    if sha_r.y + sha_r.h > rect.y && sha_r.y < rect.y + rect.h {
        push_hit(app, sha_r, HitAction::GitCopySha(detail.full_sha.clone()), CursorKind::Pointer, Some("Copy full commit SHA"));
    }
    mx += sha_w + 10.0;

    let mut right_edge = lx + inner_w;
    if let Some(ref url) = remote_url {
        let lbl = format!("{} ↗", remote_host_label(url));
        let rw = gfx.measure_text(&lbl, FontKey::Ui115) + 14.0;
        if right_edge - rw > mx + 60.0 {
            let rr = Rect::new(right_edge - rw, meta_y, rw, 20.0);
            let r_hov = ui_hovered(app, rr);
            let r_press = ui_pressed(app, rr);
            if let Some(bg) = interactive_bg(r_hov, r_press, false, false, pal) {
                gfx.fill_rounded_rect(rr, 4.0, bg);
            }
            gfx.draw_text(&lbl, rr, FontKey::Ui115, if r_hov || r_press { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
            if rr.y + rr.h > rect.y && rr.y < rect.y + rect.h {
                push_hit(app, rr, HitAction::GitTreeOpenCommitRemote(detail.full_sha.clone()), CursorKind::Pointer, Some("Open commit in browser"));
            }
            right_edge -= rw + 8.0;
        }
    }

    draw_git_author_avatar(app, gfx, mx + 8.5, meta_y + 10.0, 8.5, &detail.author, &detail.email);
    mx += 23.0;
    let dt = if detail.date_fmt.is_empty() { &detail.rel_time } else { &detail.date_fmt };
    let auth_lbl = format!("{} · {}", detail.author, dt);
    let auth_w = (right_edge - mx).max(20.0);
    gfx.draw_text(&auth_lbl, Rect::new(mx, meta_y, auth_w, 20.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
    y += 26.0;

    let summary_lbl = format!(
        "{} {} changed",
        detail.files.len(),
        if detail.files.len() == 1 { "file" } else { "files" }
    );
    let sw = gfx.measure_text(&summary_lbl, FontKey::Ui115) + 4.0;
    gfx.draw_text(&summary_lbl, Rect::new(lx, y, sw, 16.0), FontKey::Ui115, pal.text_dim, TextAlign::Left);
    let mut sx = lx + sw + 10.0;
    if detail.additions > 0 {
        let a_lbl = format!("+{}", detail.additions);
        let aw = gfx.measure_text(&a_lbl, FontKey::Mono11) + 4.0;
        gfx.draw_text(&a_lbl, Rect::new(sx, y, aw, 16.0), FontKey::Mono11, theme::ACCENT_GREEN, TextAlign::Left);
        sx += aw + 6.0;
    }
    let d_lbl = if detail.deletions > 0 { Some(format!("-{}", detail.deletions)) } else { None };
    if let Some(ref dl) = d_lbl {
        let dw = gfx.measure_text(dl, FontKey::Mono11) + 4.0;
        gfx.draw_text(dl, Rect::new(sx, y, dw, 16.0), FontKey::Mono11, theme::ACCENT_RED, TextAlign::Left);
        sx += dw + 8.0;
    }
    let repo_root_c = app.panes[pane_idx].git.as_ref().map(|g| g.root.clone());
    if let Some(rr_c) = repo_root_c {
        let mut ax = lx + inner_w;
        for (lbl, act, danger) in [
            ("Reset Hard", HitAction::GitResetPrompt { repo_root: rr_c.clone(), sha: detail.full_sha.clone(), mode: crate::git::GitResetMode::Hard }, true),
            ("Reset Soft", HitAction::GitResetPrompt { repo_root: rr_c.clone(), sha: detail.full_sha.clone(), mode: crate::git::GitResetMode::Soft }, false),
            ("Rebase Onto", HitAction::GitInteractiveRebaseOpen { repo_root: rr_c.clone(), onto_sha: detail.full_sha.clone() }, false),
            ("Cherry-pick", HitAction::GitCherryPick(detail.full_sha.clone()), false),
        ] {
            let bw = gfx.measure_text(lbl, FontKey::Ui11) + 12.0;
            if ax - bw < sx + 4.0 {
                break;
            }
            let br = Rect::new(ax - bw, y - 2.0, bw, 20.0);
            let hov = ui_hovered(app, br);
            if hov {
                gfx.fill_rounded_rect(br, 4.0, pal.bg_hover);
            }
            gfx.draw_text(lbl, br, FontKey::Ui11, if hov && danger { theme::ACCENT_RED } else if hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
            if br.y + br.h > rect.y && br.y < rect.y + rect.h {
                push_hit(app, br, act, CursorKind::Pointer, None);
            }
            ax -= bw + 4.0;
        }
    }
    y += 20.0;

    if app.panes[pane_idx].git_tree.diff_search.open {
        let bar_r = Rect::new(lx, y, inner_w, 26.0);
        gfx.fill_rounded_rect(bar_r, 5.0, pal.bg_input_focus);
        gfx.stroke_rounded_rect(bar_r, 5.0, pal.border_focus, 1.0);
        app.panes[pane_idx].git_tree.diff_search.input.draw(gfx, Rect::new(bar_r.x + 8.0, bar_r.y, (bar_r.w - 64.0).max(40.0), bar_r.h), FontKey::Mono115, pal);
        let prev_r = Rect::new(bar_r.x + bar_r.w - 58.0, bar_r.y + 2.0, 18.0, 22.0);
        let next_r = Rect::new(bar_r.x + bar_r.w - 39.0, bar_r.y + 2.0, 18.0, 22.0);
        let cl_r = Rect::new(bar_r.x + bar_r.w - 20.0, bar_r.y + 2.0, 18.0, 22.0);
        gfx.draw_text(theme::icons::ARROW_UP, prev_r, FontKey::Icon10, pal.text_secondary, TextAlign::Center);
        gfx.draw_text(theme::icons::CHEVRON_DOWN, next_r, FontKey::Icon10, pal.text_secondary, TextAlign::Center);
        gfx.draw_text(theme::icons::CLOSE, cl_r, FontKey::Icon10, pal.text_muted, TextAlign::Center);
        push_hit(app, prev_r, HitAction::DiffSearchPrev, CursorKind::Pointer, None);
        push_hit(app, next_r, HitAction::DiffSearchNext, CursorKind::Pointer, None);
        push_hit(app, cl_r, HitAction::DiffSearchClose, CursorKind::Pointer, None);
        y += 30.0;
    }

    gfx.draw_line(lx, y, lx + inner_w, y, pal.border_subtle, 1.0);
    y += 12.0;

    let body_r = rect;

    for (idx, f) in detail.files.iter().enumerate() {
        let open_t = anim_open[idx];
        let diff_h = full_heights[idx] * open_t;
        let show_body = diff_h >= 2.0;
        let card_h = if !show_body { 34.0 } else { 34.0 + diff_h };
        if y + card_h < body_r.y {
            y += card_h + 10.0;
            continue;
        }
        if y > body_r.y + body_r.h {
            break;
        }

        let hdr_r = Rect::new(lx, y, inner_w, 34.0);
        let hdr_hov = ui_hovered(app, hdr_r);
        let (card_r, body_card_r) = draw_upside_down_diff_card(gfx, lx, y, inner_w, diff_h, !show_body, hdr_hov, pal);

        let cx = lx + 14.0;
        let cy = y + 17.0;
        let (sa, ca) = (open_t * std::f32::consts::FRAC_PI_2).sin_cos();
        let rot = |dx: f32, dy: f32| (cx + dx * ca - dy * sa, cy + dx * sa + dy * ca);
        let p0 = rot(-1.5, -3.5);
        let p1 = rot(2.0, 0.0);
        let p2 = rot(-1.5, 3.5);
        gfx.draw_round_line(p0.0, p0.1, p1.0, p1.1, pal.text_muted, 1.2);
        gfx.draw_round_line(p1.0, p1.1, p2.0, p2.1, pal.text_muted, 1.2);

        gfx.draw_text(
            f.badge.short_badge(),
            Rect::new(lx + 25.0, y, 16.0, 34.0),
            FontKey::Mono11,
            git_state_color(f.badge),
            TextAlign::Center,
        );

        let mut stat_rx = lx + inner_w - 10.0;
        if f.deletions > 0 {
            let dl = format!("-{}", f.deletions);
            let dw = gfx.measure_text(&dl, FontKey::Mono11) + 4.0;
            gfx.draw_text(&dl, Rect::new(stat_rx - dw, y, dw, 34.0), FontKey::Mono11, theme::ACCENT_RED, TextAlign::Right);
            stat_rx -= dw + 6.0;
        }
        if f.additions > 0 {
            let al = format!("+{}", f.additions);
            let aw = gfx.measure_text(&al, FontKey::Mono11) + 4.0;
            gfx.draw_text(&al, Rect::new(stat_rx - aw, y, aw, 34.0), FontKey::Mono11, theme::ACCENT_GREEN, TextAlign::Right);
            stat_rx -= aw + 8.0;
        }

        let path_x = lx + 44.0;
        let path_w = (stat_rx - path_x).max(20.0);
        draw_diff_path_label(gfx, path_x, y, path_w, 34.0, &f.path, pal);

        let hy0 = hdr_r.y.max(body_r.y);
        let hy1 = (hdr_r.y + hdr_r.h).min(body_r.y + body_r.h);
        if hy1 > hy0 {
            push_hit(
                app,
                Rect::new(hdr_r.x, hy0, hdr_r.w, hy1 - hy0),
                HitAction::GitTreeToggleFile(f.path.clone()),
                CursorKind::Pointer,
                None,
            );
        }

        if show_body {
            let ckey = format!("commit:{}\0{}", detail.full_sha, f.path);
            let clip_rad = (9.0_f32).min((body_card_r.h * 0.5 - 1.0).max(1.0));
            if f.lines.is_empty() {
                gfx.draw_text(
                    if f.is_binary { "Binary file changed" } else { "No textual diff" },
                    body_card_r,
                    FontKey::Ui115,
                    pal.text_dim,
                    TextAlign::Center,
                );
            } else if diff_split {
                draw_zed_split_diff_rows(app, gfx, body_card_r, body_r, clip_rad, Some(&ckey), &f.split_rows, 0.0, None, pal);
            } else {
                draw_zed_diff_rows(app, gfx, body_card_r, body_r, clip_rad, Some(&ckey), &f.lines, 0.0, false, None, pal);
            }
            finish_upside_down_diff_card(gfx, card_r, body_card_r, false, hdr_hov, pal);
        }

        y += card_h + 10.0;
    }

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, body_r, total_h, scroll_y, Some(ScrollTarget::GitCommitDiff(pane_idx)), pal);
}

fn git_state_color(st: GitFileState) -> Color {
    match st {
        GitFileState::Modified | GitFileState::Renamed => theme::ACCENT_AMBER,
        GitFileState::Added => theme::ACCENT_GREEN,
        GitFileState::Deleted | GitFileState::Conflict => theme::ACCENT_RED,
        GitFileState::Untracked => theme::ACCENT_CYAN,
    }
}

fn draw_network_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    gfx.push_clip(rect);
    let saved = app.settings.saved_network_locations.clone();
    let entries_len = app.panes[pane_idx].visible_entries.len();
    let loading = app.panes[pane_idx].loading;
    let container = app.panes[pane_idx].network_container.clone();

    let x_pad = 30.0;
    let avail_w = (rect.w - x_pad * 2.0 - 10.0).max(240.0);
    let mut content_h = 81.0;
    if !saved.is_empty() && container.is_none() {
        content_h += 22.0 + saved.len() as f32 * 46.0 + 22.0;
    }
    if entries_len > 0 {
        content_h += 22.0 + entries_len as f32 * 46.0;
    }
    content_h += 24.0;

    let max_scroll = (content_h - rect.h).max(0.0);
    app.panes[pane_idx].max_scroll = max_scroll;
    if app.panes[pane_idx].scroll_y > max_scroll {
        app.panes[pane_idx].scroll_y = max_scroll;
        app.panes[pane_idx].target_scroll_y = max_scroll;
    }
    let scroll_y = app.panes[pane_idx].scroll_y;
    let lx = rect.x + x_pad;
    let mut y = rect.y + 26.0 - scroll_y;

    let title = container
        .as_deref()
        .map(|c| c.trim_start_matches('\\'))
        .unwrap_or("Network");
    let sub = if container.is_some() {
        "Shared folders available on this host."
    } else {
        "Mapped drives, LAN devices, and FTP / FTPS servers."
    };
    let right_ctrl_w = 248.0_f32.min(avail_w * 0.55);
    gfx.draw_text(
        title,
        Rect::new(lx, y, (avail_w - right_ctrl_w - 8.0).max(80.0), 22.0),
        FontKey::Ui14Semi,
        pal.text_primary,
        TextAlign::Left,
    );

    let ref_w = 72.0;
    let ref_r = Rect::new(lx + avail_w - ref_w, y - 1.0, ref_w, 24.0);
    let ref_hov = ui_hovered(app, ref_r);
    if ref_hov {
        gfx.fill_rounded_rect(ref_r, 6.0, pal.bg_hover);
    }
    gfx.draw_text(theme::icons::REFRESH, Rect::new(ref_r.x + 8.0, ref_r.y, 14.0, ref_r.h), FontKey::Icon12, if ref_hov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
    gfx.draw_text("Refresh", Rect::new(ref_r.x + 25.0, ref_r.y, 44.0, ref_r.h), FontKey::Ui115, if ref_hov { pal.text_primary } else { pal.text_muted }, TextAlign::Left);
    if ref_r.y + ref_r.h > rect.y && ref_r.y < rect.y + rect.h {
        push_hit(app, ref_r, HitAction::NavRefresh, CursorKind::Pointer, Some("Rescan network (F5)"));
    }

    y += 23.0;
    gfx.draw_text(sub, Rect::new(lx, y, avail_w, 18.0), FontKey::Ui12, pal.text_muted, TextAlign::Left);
    y += 32.0;

    if loading {
        gfx.draw_text("Scanning network locations...", Rect::new(lx, y + 12.0, avail_w, 24.0), FontKey::Ui125, pal.text_dim, TextAlign::Left);
        gfx.pop_clip();
        return;
    }

    if (saved.is_empty() || container.is_some()) && entries_len == 0 {
        let cy = rect.y + (rect.h * 0.48).max(140.0) - 36.0;
        let icon_r = Rect::new(rect.x + (rect.w - 40.0) * 0.5, cy, 40.0, 40.0);
        if let Some(bmp) = app.icon_cache.get("stock:network") {
            draw_bitmap_fit(gfx, bmp, icon_r, 0.92);
        } else {
            gfx.draw_text(theme::icons::GLOBE, icon_r, FontKey::Icon22, pal.text_muted, TextAlign::Center);
        }
        gfx.draw_text(
            if container.is_some() { "No accessible shares found" } else { "No network locations yet" },
            Rect::new(rect.x + 24.0, cy + 48.0, (rect.w - 48.0).max(120.0), 22.0),
            FontKey::Ui13,
            pal.text_primary,
            TextAlign::Center,
        );
        gfx.draw_text(
            "Connect an SMB share or add an FTP / FTPS server.",
            Rect::new(rect.x + 24.0, cy + 70.0, (rect.w - 48.0).max(120.0), 18.0),
            FontKey::Ui115,
            pal.text_muted,
            TextAlign::Center,
        );
        let w1 = 104.0;
        let w2 = 100.0;
        let gap = 8.0;
        let start_x = rect.x + (rect.w - (w1 + gap + w2)) * 0.5;
        let btn_y = cy + 100.0;
        let btn_map = Rect::new(start_x, btn_y, w1, 28.0);
        draw_ui_button_view(app, gfx, btn_map, "Map drive", UiBtnVariant::Primary, true, pal);
        push_hit(app, btn_map, HitAction::OpenNetworkConnectModal, CursorKind::Pointer, Some("Connect Share / Map Drive"));

        let btn_ftp = Rect::new(btn_map.x + w1 + gap, btn_y, w2, 28.0);
        draw_ui_button_view(app, gfx, btn_ftp, "FTP / FTPS", UiBtnVariant::Secondary, true, pal);
        push_hit(app, btn_ftp, HitAction::OpenFtpConnectModal, CursorKind::Pointer, Some("Connect FTP / FTPS Server"));
        gfx.pop_clip();
        return;
    }

    if !saved.is_empty() && container.is_none() {
        gfx.draw_text("Saved connections", Rect::new(lx, y, avail_w, 18.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);
        y += 22.0;
        for (idx, item) in saved.iter().enumerate() {
            let row = Rect::new(lx - 8.0, y, avail_w + 16.0, 44.0);
            if row.y + row.h >= rect.y && row.y <= rect.y + rect.h {
                let rem_r = Rect::new(lx + avail_w - 26.0, y + 9.0, 26.0, 26.0);
                let rem_hov = ui_hovered(app, rem_r);
                let row_hov = !rem_hov && ui_hovered(app, row);
                if row_hov || rem_hov {
                    gfx.fill_rounded_rect(row, 8.0, pal.bg_hover);
                }

                let low = item.to_ascii_lowercase();
                let proto = if low.starts_with("ftps://") {
                    "FTPS"
                } else if low.starts_with("ftp://") {
                    "FTP"
                } else {
                    "SMB"
                };
                let icon_box = Rect::new(lx, y + 12.0, 20.0, 20.0);
                if proto == "SMB" {
                    gfx.draw_text(theme::icons::MAP_DRIVE, icon_box, FontKey::Icon14, pal.text_secondary, TextAlign::Center);
                } else {
                    gfx.draw_text(theme::icons::GLOBE, icon_box, FontKey::Icon14, theme::ACCENT_CYAN, TextAlign::Center);
                }
                let text_x = lx + 32.0;
                gfx.draw_text(item, Rect::new(text_x, y + 5.0, (avail_w - 130.0).max(80.0), 18.0), FontKey::Mono115, if row_hov { pal.text_primary } else { pal.text_body }, TextAlign::Left);
                gfx.draw_text(proto, Rect::new(text_x, y + 23.0, 80.0, 15.0), FontKey::Ui11, pal.text_dim, TextAlign::Left);

                if idx + 1 < saved.len() && !row_hov && !rem_hov {
                    gfx.draw_line(text_x, y + 44.5, lx + avail_w, y + 44.5, pal.border_row, 1.0);
                }
                let hy0 = row.y.max(rect.y);
                let hy1 = (row.y + row.h).min(rect.y + rect.h);
                if hy1 > hy0 {
                    push_hit(app, Rect::new(row.x, hy0, row.w, hy1 - hy0), HitAction::NetworkOpenSaved(item.clone()), CursorKind::Pointer, Some("Click to connect"));
                    if row_hov || rem_hov {
                        if rem_hov {
                            gfx.fill_rounded_rect(rem_r, 5.0, pal.bg_selected);
                        }
                        gfx.draw_text(theme::icons::CLOSE, rem_r, FontKey::Icon10, if rem_hov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
                    }
                    let ry0 = rem_r.y.max(rect.y);
                    let ry1 = (rem_r.y + rem_r.h).min(rect.y + rect.h);
                    if ry1 > ry0 {
                        push_hit(app, Rect::new(rem_r.x, ry0, rem_r.w, ry1 - ry0), HitAction::NetworkRemoveSaved(item.clone()), CursorKind::Pointer, Some("Remove saved connection"));
                    }
                }
            }
            y += 46.0;
        }
        y += 22.0;
    }

    if entries_len > 0 {
        gfx.draw_text(
            if container.is_some() { "Shared folders" } else { "Connected & discovered" },
            Rect::new(lx, y, avail_w, 18.0),
            FontKey::Ui11,
            pal.text_dim,
            TextAlign::Left,
        );
        y += 22.0;
        let entries_vec = std::mem::take(&mut app.panes[pane_idx].visible_entries);
        for (idx, entry) in entries_vec.iter().enumerate() {
            let row = Rect::new(lx - 8.0, y, avail_w + 16.0, 44.0);
            if row.y + row.h >= rect.y && row.y <= rect.y + rect.h {
                let is_mapped = entry.modified_label == "Mapped Drive";
                let disc_r = Rect::new(lx + avail_w - 76.0, y + 10.0, 76.0, 24.0);
                let disc_hov = is_mapped && ui_hovered(app, disc_r);
                let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
                let is_hov = !disc_hov && ui_hovered(app, row);
                if is_sel {
                    gfx.fill_rounded_rect(row, 8.0, pal.bg_selected);
                } else if is_hov || disc_hov {
                    gfx.fill_rounded_rect(row, 8.0, pal.bg_hover);
                }

                let icon_box = Rect::new(lx, y + 11.0, 22.0, 22.0);
                if let Some(bmp) = app.icon_cache.get(if is_mapped { "stock:drive" } else { "stock:network" }) {
                    draw_bitmap_fit(gfx, bmp, icon_box, 1.0);
                } else {
                    gfx.draw_text(if is_mapped { theme::icons::DRIVE } else { theme::icons::MONITOR }, icon_box, FontKey::Icon14, pal.text_secondary, TextAlign::Center);
                }

                let text_x = lx + 32.0;
                let right_pad = if is_mapped && (is_hov || disc_hov || is_sel) { 86.0 } else { 180.0 };
                gfx.draw_text(&entry.name, Rect::new(text_x, y + 5.0, (avail_w - right_pad - 32.0).max(80.0), 18.0), FontKey::Ui125, pal.text_primary, TextAlign::Left);
                gfx.draw_text(&entry.display_rel, Rect::new(text_x, y + 23.0, (avail_w - right_pad - 32.0).max(80.0), 15.0), FontKey::Mono11, pal.text_dim, TextAlign::Left);
                if idx + 1 < entries_vec.len() && !is_hov && !is_sel && !disc_hov {
                    gfx.draw_line(text_x, y + 44.5, lx + avail_w, y + 44.5, pal.border_row, 1.0);
                }
                let hy0 = row.y.max(rect.y);
                let hy1 = (row.y + row.h).min(rect.y + rect.h);
                if is_mapped && (is_hov || disc_hov || is_sel) {
                    if disc_hov {
                        gfx.fill_rounded_rect(disc_r, 5.0, pal.bg_selected);
                    }
                    gfx.draw_text("Disconnect", disc_r, FontKey::Ui115, if disc_hov { theme::ACCENT_RED } else { pal.text_muted }, TextAlign::Center);
                    let drive_key = entry.path.to_string_lossy().trim_end_matches('\\').to_string();
                    if hy1 > hy0 {
                        let dy0 = disc_r.y.max(rect.y);
                        let dy1 = (disc_r.y + disc_r.h).min(rect.y + rect.h);
                        if dy1 > dy0 {
                            push_hit(app, Rect::new(disc_r.x, dy0, disc_r.w, dy1 - dy0), HitAction::NetworkDisconnect(drive_key), CursorKind::Pointer, Some("Disconnect mapped drive"));
                        }
                    }
                } else {
                    gfx.draw_text(&entry.modified_label, Rect::new(lx + avail_w - 150.0, y, 150.0, 44.0), FontKey::Ui115, pal.text_dim, TextAlign::Right);
                }
                if hy1 > hy0 {
                    push_hit(app, Rect::new(row.x, hy0, row.w, hy1 - hy0), HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, Some("Double-click to open"));
                }
            }
            y += 46.0;
        }
        app.panes[pane_idx].visible_entries = entries_vec;
    }

    gfx.pop_clip();
    draw_scrollbar_interactive(app, gfx, rect, content_h, scroll_y, Some(ScrollTarget::PaneVertical(pane_idx)), pal);
}

fn draw_network_empty_state(app: &mut VelumApp, gfx: &Renderer, body: Rect, pane_idx: usize, pal: &Palette) {
    draw_network_pane(app, gfx, body, pane_idx, pal);
}

fn draw_bitmap_fit(gfx: &Renderer, bmp: &windows::Win32::Graphics::Direct2D::ID2D1Bitmap1, box_r: Rect, opacity: f32) {
    let (bw, bh) = Renderer::bitmap_size(bmp);
    let scale = (box_r.w / bw.max(1.0)).min(box_r.h / bh.max(1.0));
    let dw = bw * scale;
    let dh = bh * scale;
    let dst = Rect::new(
        box_r.x + (box_r.w - dw) * 0.5,
        box_r.y + (box_r.h - dh) * 0.5,
        dw,
        dh,
    );
    gfx.draw_bitmap(bmp, dst, opacity);
}

fn draw_filled_cloud_icon(gfx: &Renderer, r: Rect, is_dark: bool, active: bool) {
    let w = r.w;
    let h = r.h;
    let (grey, white) = if is_dark {
        if active {
            (Color::rgb(0x9A, 0x9E, 0xA6), Color::rgb(0xFF, 0xFF, 0xFF))
        } else {
            (Color::rgba(0x9A, 0x9E, 0xA6, 0.85), Color::rgba(0xFF, 0xFF, 0xFF, 0.90))
        }
    } else if active {
        (Color::rgb(0xA1, 0xA1, 0xAA), Color::rgb(0x3F, 0x3F, 0x46))
    } else {
        (Color::rgb(0xB4, 0xB4, 0xBC), Color::rgb(0x52, 0x52, 0x5B))
    };

    gfx.fill_ellipse(r.x + w * 0.28, r.y + h * 0.54, w * 0.22, h * 0.21, grey);
    gfx.fill_rounded_rect(
        Rect::new(r.x + w * 0.06, r.y + h * 0.52, w * 0.36, h * 0.25),
        h * 0.125,
        grey,
    );
    gfx.fill_ellipse(r.x + w * 0.59, r.y + h * 0.41, w * 0.25, h * 0.24, white);
    gfx.fill_ellipse(r.x + w * 0.77, r.y + h * 0.56, w * 0.17, h * 0.17, white);
    gfx.fill_rounded_rect(
        Rect::new(r.x + w * 0.33, r.y + h * 0.48, w * 0.61, h * 0.29),
        h * 0.145,
        white,
    );
}

fn draw_onedrive_cloud_icon(gfx: &Renderer, r: Rect) {
    let w = r.w;
    let h = r.h;
    let deep = Color::rgb(0x03, 0x64, 0xB8);
    let mid = Color::rgb(0x00, 0x78, 0xD4);
    let light = Color::rgb(0x28, 0xA8, 0xEA);
    let sky = Color::rgb(0x50, 0xD9, 0xFF);

    gfx.fill_ellipse(r.x + w * 0.56, r.y + h * 0.43, w * 0.28, h * 0.24, deep);
    gfx.fill_ellipse(r.x + w * 0.31, r.y + h * 0.52, w * 0.26, h * 0.24, mid);
    gfx.fill_rounded_rect(
        Rect::new(r.x + w * 0.08, r.y + h * 0.52, w * 0.84, h * 0.30),
        h * 0.15,
        light,
    );
    gfx.fill_ellipse(r.x + w * 0.68, r.y + h * 0.61, w * 0.25, h * 0.20, sky);
}

pub(crate) fn cloud_logo_key(name: &str, is_dark: bool) -> Option<&'static str> {
    let low = name.to_ascii_lowercase();
    if low.contains("onedrive") {
        Some("cloud_logo:onedrive")
    } else if low.contains("google drive") {
        Some("cloud_logo:gdrive")
    } else if low.contains("icloud") {
        Some("cloud_logo:icloud")
    } else if low.contains("dropbox") {
        Some("cloud_logo:dropbox")
    } else if low.contains("proton") {
        Some("cloud_logo:proton")
    } else if low == "box" || low.starts_with("box ") {
        Some("cloud_logo:box")
    } else if low.contains("mega") {
        Some("cloud_logo:mega")
    } else if low.contains("nextcloud") {
        Some("cloud_logo:nextcloud")
    } else if low.contains("pcloud") {
        Some("cloud_logo:pcloud")
    } else if low.contains("owncloud") {
        Some(if is_dark { "cloud_logo:owncloud_light" } else { "cloud_logo:owncloud_dark" })
    } else if low.contains("synology") {
        Some("cloud_logo:synology")
    } else if low.contains("infomaniak") || low.contains("kdrive") {
        Some("cloud_logo:kdrive")
    } else if low.contains("lucid") {
        Some("cloud_logo:lucidlink")
    } else if low.contains("jottacloud") {
        Some("cloud_logo:jottacloud")
    } else if low.contains("sync.com") {
        Some("cloud_logo:sync")
    } else if low.contains("magenta") {
        Some("cloud_logo:magentacloud")
    } else if low.contains("yandex") {
        Some("cloud_logo:yandex")
    } else if low.contains("seadrive") {
        Some("cloud_logo:seadrive")
    } else if low.contains("nutstore") {
        Some("cloud_logo:nutstore")
    } else if low.contains("ox drive") {
        Some("cloud_logo:oxdrive")
    } else {
        None
    }
}

fn draw_cloud_provider_logo(app: &VelumApp, gfx: &Renderer, r: Rect, name: &str, is_dark: bool) {
    if let Some(key) = cloud_logo_key(name, is_dark) {
        if let Some(bmp) = app.icon_cache.get(key) {
            draw_bitmap_fit(gfx, bmp, r, 1.0);
            return;
        }
    }
    let low = name.to_ascii_lowercase();
    if low.contains("autodesk") {
        let x = r.x;
        let y = r.y;
        let w = r.w;
        let h = r.h;
        let p = |u: f32, v: f32| (x + (u / 24.0) * w, y + (v / 24.0) * h);
        let fg = if is_dark { Color::rgb(0xFF, 0xFF, 0xFF) } else { Color::rgb(0x18, 0x18, 0x1B) };
        gfx.fill_polygon(
            &[
                p(0.0, 20.20),
                p(14.83, 11.07),
                p(22.45, 11.07),
                p(22.85, 11.35),
                p(22.69, 11.89),
                p(15.47, 16.21),
                p(14.83, 17.47),
                p(14.83, 20.20),
                p(24.0, 20.20),
                p(24.0, 4.36),
                p(23.42, 3.80),
                p(14.66, 3.80),
                p(0.0, 12.89),
            ],
            fg,
        );
    } else if low.contains("onedrive") {
        draw_onedrive_cloud_icon(gfx, r);
    } else {
        draw_filled_cloud_icon(gfx, r, is_dark, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::text_input::TextInput;

    #[test]
    fn batch_preview_supports_tokens_dates_ids_and_replace() {
        let br = BatchRenameState {
            pane_id: 0,
            targets: vec![
                BatchTarget {
                    path: PathBuf::from(r"C:\tmp\img1.jpg"),
                    orig_name: "img1.jpg".into(),
                    is_dir: false,
                    modified_unix: 1_766_400_000,
                    unique_id: "a1b2c3".into(),
                },
                BatchTarget {
                    path: PathBuf::from(r"C:\tmp\img2.png"),
                    orig_name: "img2.png".into(),
                    is_dir: false,
                    modified_unix: 1_766_400_000,
                    unique_id: "x9y8z7".into(),
                },
            ],
            pattern_mode: true,
            pattern_input: {
                let mut t = TextInput::new("");
                t.set_text("{n} - Wallpaper_{id}_{date}", false);
                t
            },
            find_input: TextInput::new(""),
            replace_input: TextInput::new(""),
            active_field: 0,
            sequential: false,
            preserve_ext: true,
            ignore_case: true,
            use_regex: false,
            start_num: 1,
            step_num: 1,
            pad_width: 0,
            case_mode: BatchCaseMode::AsIs,
            id_seed: 1,
        };

        let p0 = compute_batch_preview(&br.targets[0], 0, &br);
        let p1 = compute_batch_preview(&br.targets[1], 1, &br);
        assert!(p0.highlighted.starts_with("01 - Wallpaper_a1b2c3_202"));
        assert_eq!(p0.suffix, ".jpg");
        assert!(p1.highlighted.starts_with("02 - Wallpaper_x9y8z7_202"));
        assert_eq!(p1.suffix, ".png");

        let mut br_rep = br.clone();
        br_rep.pattern_mode = false;
        br_rep.find_input.set_text("IMG", false);
        br_rep.replace_input.set_text("Shot", false);
        br_rep.sequential = true;
        br_rep.case_mode = BatchCaseMode::Lower;
        let pr = compute_batch_preview(&br_rep.targets[0], 0, &br_rep);
        assert_eq!(pr.full_name, "shot1_01.jpg");

        let mut br_rx = br.clone();
        br_rx.pattern_mode = false;
        br_rx.use_regex = true;
        br_rx.find_input.set_text(r"\d+", false);
        br_rx.replace_input.set_text("99", false);
        br_rx.start_num = 10;
        br_rx.step_num = 5;
        br_rx.pad_width = 3;
        br_rx.sequential = true;
        let pr_rx = compute_batch_preview(&br_rx.targets[1], 1, &br_rx);
        assert_eq!(pr_rx.full_name, "img99_015.png");
    }

    #[test]
    fn context_menu_origin_prefers_bottom_right_then_top_right() {
        assert_eq!(
            compute_context_menu_origin(200.0, 150.0, 260.0, 300.0, 1000.0, 700.0, 8.0),
            (200.0, 150.0)
        );
        assert_eq!(
            compute_context_menu_origin(200.0, 620.0, 260.0, 300.0, 1000.0, 700.0, 8.0),
            (200.0, 320.0)
        );
        assert_eq!(
            compute_context_menu_origin(900.0, 150.0, 260.0, 300.0, 1000.0, 700.0, 8.0),
            (640.0, 150.0)
        );
        assert_eq!(
            compute_context_menu_origin(900.0, 620.0, 260.0, 300.0, 1000.0, 700.0, 8.0),
            (640.0, 320.0)
        );
        assert_eq!(
            compute_context_menu_origin(200.0, 260.0, 260.0, 400.0, 1000.0, 500.0, 8.0),
            (200.0, 8.0)
        );
        assert_eq!(
            compute_context_menu_origin(200.0, 240.0, 260.0, 400.0, 1000.0, 500.0, 8.0),
            (200.0, 92.0)
        );
    }
}
