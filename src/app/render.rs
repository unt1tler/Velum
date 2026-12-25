use std::path::PathBuf;
use std::time::Instant;

use crate::fs::{FileEntry, FileKind, FileTag, QuickPreviewData, format_drive_space, format_size};
use crate::gfx::{FontKey, Rect, Renderer, TextAlign};
use crate::git::GitFileState;
use crate::layout::ShellLayout;
use crate::platform::CursorKind;
use crate::theme::{self, Color, Palette};

use super::state::*;
use super::{VelumApp, filter_palette};

pub fn render_app(app: &mut VelumApp, gfx: &mut Renderer, layout: &ShellLayout) {
    app.hits.clear();
    let pal = app.palette;

    gfx.begin_draw(theme::TRANSPARENT);

    gfx.set_cleartype(false);
    draw_sidebar(app, gfx, layout.sidebar, &pal);

    draw_tab_bar(app, gfx, layout.tab_bar, layout.tab_strip, layout.win_controls, &pal);

    gfx.set_cleartype(true);

    draw_toolbar(app, gfx, layout, &pal);

    draw_subtoolbar(app, gfx, layout.subtoolbar, &pal);

    gfx.fill_rect(layout.workspace, pal.bg_main);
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
    draw_pane(app, gfx, layout.pane_primary, 0, &pal);
    if let Some(div_rect) = layout.split_divider {
        draw_split_divider(app, gfx, div_rect, app.split_vertical, &pal);
    }
    if let Some(sec_rect) = layout.pane_secondary {
        draw_pane(app, gfx, sec_rect, 1, &pal);
    }
    if let Some(prev_rect) = layout.preview_pane {
        draw_preview_pane(app, gfx, prev_rect, &pal);
    }
    draw_status_bar(app, gfx, layout.status_bar, &pal);

    draw_toast(app, gfx, layout.workspace, layout.window, &pal);
    draw_drag_overlays(app, gfx, layout, &pal);
    draw_active_menu(app, gfx, layout.window, &pal);
    draw_active_modal(app, gfx, layout.window, &pal);

    gfx.stroke_rect(layout.window, pal.border_window, 1.0);
    gfx.end_draw();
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
fn ui_hovered(app: &VelumApp, rect: Rect) -> bool {
    app.active_menu.is_none()
        && app.active_modal.is_none()
        && rect.contains(app.mouse_x, app.mouse_y)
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
        && target_dir.is_dir()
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
        return path.is_dir() && !crate::app::is_drag_target_forbidden(paths, path);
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
fn modal_hovered(app: &VelumApp, rect: Rect) -> bool {
    rect.contains(app.mouse_x, app.mouse_y)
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
    let mut y = rect.y + 12.0;

    if collapsed {
        let btn = Rect::new(rect.x + (rect.w - 28.0) * 0.5, y, 28.0, 26.0);
        let hovered = ui_hovered(app, btn);
        if hovered {
            gfx.fill_rounded_rect(btn, 6.0, pal.bg_hover);
        }
        draw_sidebar_toggle_icon(
            gfx,
            btn,
            true,
            if hovered { pal.text_primary } else { pal.text_muted },
        );
        push_hit(app, btn, HitAction::SidebarToggle, CursorKind::Pointer, Some("Expand Sidebar"));
    } else {
        let logo_r = Rect::new(rect.x + 18.0, y + 4.0, 18.0, 18.0);
        let logo_col = if pal.is_dark { Color::rgb(0xF3, 0xF3, 0xF3) } else { Color::rgb(0x18, 0x18, 0x1B) };
        gfx.draw_velum_logo(logo_r, logo_col);
        let btn = Rect::new(rect.x + rect.w - 36.0, y, 26.0, 26.0);
        let hovered = ui_hovered(app, btn);
        if hovered {
            gfx.fill_rounded_rect(btn, 6.0, pal.bg_hover);
        }
        draw_sidebar_toggle_icon(
            gfx,
            btn,
            false,
            if hovered { pal.text_primary } else { pal.text_muted },
        );
        push_hit(app, btn, HitAction::SidebarToggle, CursorKind::Pointer, Some("Collapse Sidebar"));
    }
    y += 32.0;

    for (section_idx, (title, items)) in app.sidebar_groups.iter().enumerate() {
        if *title == "TAGS" && !app.show_tags {
            continue;
        }
        if section_idx > 0 {
            y += 7.0;
        }
        if !title.is_empty() && !collapsed {
            gfx.draw_text(
                title,
                Rect::new(rect.x + 16.0, y, rect.w - 24.0, 16.0),
                FontKey::Ui105Semi,
                pal.text_dim,
                TextAlign::Left,
            );
            y += 18.0;
        }

        for item in items {
            if y > rect.y + rect.h - 6.0 {
                break;
            }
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
            let row = Rect::new(rect.x + 8.0, y, rect.w - 16.0, row_h);
            let active = app.active_nav == item.id;
            let hovered = ui_hovered(app, row);
            let drag_info = active_drag_info(app);
            let drag_active = drag_info.is_some();
            let is_drop_dest = if let Some((paths, mx, my)) = drag_info {
                if row.contains(mx, my) {
                    match &item.target {
                        SidebarTarget::Path(p) => p.is_dir() && !crate::app::is_drag_target_forbidden(paths, p),
                        SidebarTarget::RecycleBin => true,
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
                gfx.fill_rounded_rect(row, 8.0, pal.bg_nav_active);
            } else if hovered && !drag_active {
                gfx.fill_rounded_rect(row, 8.0, pal.bg_hover);
            }

            let nav_key = format!("nav:{}", item.id);
            let cloud_brand_bmp = if item.id.starts_with("cloud-") {
                cloud_logo_key(&item.label, pal.is_dark).and_then(|k| app.icon_cache.get(k))
            } else {
                None
            };
            let custom_pin_folder = item.id.starts_with("pin-sb-").then(|| {
                app.icon_cache
                    .get("__folder_jumbo__")
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
            }).flatten();
            let shell_bmp = cloud_brand_bmp
                .or(custom_pin_folder)
                .or_else(|| app.icon_cache.get(&nav_key));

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
            push_hit_vec(
                &mut app.hits,
                row,
                HitAction::SidebarSelect(item.id.clone()),
                CursorKind::Pointer,
                None,
            );
            if !collapsed && hovered && item.id.starts_with("drive-") {
                if let SidebarTarget::Path(ref p) = item.target {
                    if app.places.drives.iter().any(|d| d.is_ejectable && d.path == *p) {
                        let ej_r = Rect::new(row.x + row.w - 22.0, row.y + (row.h - 18.0) * 0.5, 18.0, 18.0);
                        let ej_hov = ui_hovered(app, ej_r);
                        if ej_hov {
                            gfx.fill_rounded_rect(ej_r, 4.0, pal.bg_nav_active);
                        }
                        draw_eject_icon(
                            gfx,
                            Rect::new(ej_r.x + 2.0, ej_r.y + 2.0, 14.0, 14.0),
                            if ej_hov { pal.text_primary } else { pal.text_secondary },
                        );
                        push_hit_vec(
                            &mut app.hits,
                            ej_r,
                            HitAction::CtxEjectDrive(p.clone()),
                            CursorKind::Pointer,
                            Some("Eject"),
                        );
                    }
                }
            }
            y += row_h + 2.0;
        }
    }

    gfx.pop_clip();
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
        let tr = Rect::new(strip.x + idx as f32 * tab_w, bar.y + 6.0, tab_w, bar.h - 6.0);
        ui_hovered(app, tr)
    });

    gfx.push_clip(strip);
    gfx.draw_active_tab_shape(active_rect, 10.0, active_idx == 0, pal.bg_tab_active);
    gfx.pop_clip();
    gfx.draw_active_tab_border(bar, active_rect, 10.0, active_idx == 0, pal.border_subtle, 1.0);

    gfx.push_clip(strip);
    let mut x = strip.x;
    for i in 0..app.tabs.len() {
        let tab = app.tabs[i].clone();
        let is_active = tab.id == app.active_tab_id;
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
        let icon_x = if !is_active && i == active_idx + 1 {
            pill_r.x + 6.0
        } else {
            tab_rect.x + 12.0
        };
        let icon_r = Rect::new(icon_x, content_y, 16.0, content_h);
        let tab_bmp = if tab.is_home_view {
            app.icon_cache.get("nav:home")
        } else if tab.is_recycle_view {
            app.icon_cache.get("nav:trash")
        } else if tab.is_network_view || tab.ftp.is_some() {
            app.icon_cache.get("stock:network")
        } else if tab.is_cloud_view {
            None
        } else if let Some((idx, info)) = app.cloud_drive_for_path(&tab.dir) {
            if info.provider == crate::fs::CloudProvider::OneDrive {
                app.icon_cache
                    .get(&format!("nav:cloud-{idx}"))
                    .or_else(|| app.icon_cache.get("stock:onedrive"))
            } else {
                app.icon_cache.get(&format!("nav:cloud-{idx}"))
            }
        } else {
            app.icon_cache
                .get("__folder_full_sm__")
                .or_else(|| app.icon_cache.get("__folder_sm__"))
                .or_else(|| app.icon_cache.get("__folder_full_jumbo__"))
                .or_else(|| app.icon_cache.get("__folder_jumbo__"))
        };
        if let Some(bmp) = tab_bmp {
            let dst = Rect::new(icon_r.x, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
            draw_bitmap_fit(gfx, bmp, dst, 1.0);
        } else if tab.is_cloud_view {
            let dst = Rect::new(icon_r.x, icon_r.y + (icon_r.h - 16.0) * 0.5, 16.0, 16.0);
            draw_filled_cloud_icon(gfx, dst, pal.is_dark, is_active);
        } else {
            gfx.draw_text(
                if tab.is_home_view {
                    theme::icons::HOME
                } else if tab.is_recycle_view {
                    theme::icons::TRASH
                } else if tab.is_cloud_view {
                    theme::icons::CLOUD
                } else if tab.is_network_view || tab.ftp.is_some() {
                    theme::icons::GLOBE
                } else {
                    theme::icons::FOLDER
                },
                icon_r,
                FontKey::Icon12,
                if tab.is_home_view || tab.is_cloud_view {
                    theme::ACCENT_CYAN
                } else if is_active {
                    pal.text_body
                } else {
                    pal.text_muted
                },
                TextAlign::Center,
            );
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
        let title_x = icon_r.x + 22.0;
        let title_right = close_r
            .map(|r| r.x - 4.0)
            .unwrap_or_else(|| if !is_active && active_idx > 0 && i + 1 == active_idx { pill_r.x + pill_r.w - 6.0 } else { tab_rect.x + tab_rect.w - 10.0 });
        let title_r = Rect::new(
            title_x,
            content_y,
            (title_right - title_x).max(16.0),
            content_h,
        );
        gfx.draw_text(
            &tab.title,
            title_r,
            FontKey::Ui12,
            if is_active { pal.text_primary } else if hovered { pal.text_body } else { pal.text_muted },
            TextAlign::Left,
        );

        push_hit(app, tab_rect, HitAction::TabActivate(tab.id), CursorKind::Pointer, None);

        if let Some(close_r) = close_r {
            let close_hov = ui_hovered(app, close_r);
            if is_active || hovered || close_hov {
                if close_hov {
                    gfx.fill_rounded_rect(close_r, 4.0, pal.bg_hover);
                }
                gfx.draw_text(
                    theme::icons::CLOSE,
                    close_r,
                    FontKey::Icon10,
                    if close_hov { pal.text_primary } else { pal.text_muted },
                    TextAlign::Center,
                );
            }
            push_hit(app, close_r, HitAction::TabClose(tab.id), CursorKind::Pointer, Some("Close Tab"));
        }

        x += tab_w;
    }

    let plus_r = Rect::new(x + 8.0, bar.y + 7.0, 26.0, 26.0);
    if plus_r.x + plus_r.w <= strip.x + strip.w {
        let plus_hov = ui_hovered(app, plus_r);
        if plus_hov {
            gfx.fill_rounded_rect(plus_r, 6.0, pal.bg_hover);
        }
        gfx.draw_text(
            theme::icons::PLUS,
            plus_r,
            FontKey::Icon12,
            if plus_hov { pal.text_primary } else { pal.text_muted },
            TextAlign::Center,
        );
        push_hit(app, plus_r, HitAction::TabNew, CursorKind::Pointer, Some("New Tab (Ctrl+T)"));
    }
    gfx.pop_clip();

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
        let hov = ui_hovered(app, r);
        if hov {
            gfx.fill_rect(
                r,
                if is_close {
                    Color::rgba(232, 17, 35, 0.90)
                } else {
                    pal.bg_hover
                },
            );
        }
        gfx.draw_text(
            icon,
            r,
            FontKey::Icon10,
            if hov && is_close {
                Color::rgb(255, 255, 255)
            } else if hov {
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

    let back_r = Rect::new(layout.nav_btns.x, layout.nav_btns.y, 28.0, 28.0);
    let fwd_r = Rect::new(layout.nav_btns.x + 30.0, layout.nav_btns.y, 28.0, 28.0);
    let ref_r = Rect::new(layout.nav_btns.x + 60.0, layout.nav_btns.y, 28.0, 28.0);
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

    for (r, icon, enabled, act, tip) in [
        (back_r, theme::icons::CHEVRON_LEFT, can_back, HitAction::NavBack, Some("Back")),
        (fwd_r, theme::icons::CHEVRON_RIGHT, can_fwd, HitAction::NavForward, Some("Forward")),
        (ref_r, theme::icons::REFRESH, true, HitAction::NavRefresh, Some("Refresh (F5)")),
    ] {
        let hov = enabled && ui_hovered(app, r);
        if hov {
            gfx.fill_rounded_rect(r, 6.0, pal.bg_hover);
        }
        gfx.draw_text(
            icon,
            r,
            FontKey::Icon12,
            if !enabled {
                pal.text_dim
            } else if hov {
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
        let max_bx = addr.x + addr.w - 30.0;
        for (i, (label, _)) in segments.iter().enumerate() {
            let is_last = i + 1 == segments.len();
            let w = (gfx.measure_text(label, FontKey::Ui12Medium) + 10.0).min(180.0);
            if bx + w > max_bx && !is_last {
                bx += 4.0;
                continue;
            }
            let seg_r = Rect::new(bx, addr.y + 2.0, w.min((max_bx - bx).max(24.0)), addr.h - 4.0);
            let seg_hov = ui_hovered(app, seg_r);
            if seg_hov && !is_last {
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

            if !is_last && bx + 14.0 < max_bx {
                let chev_r = Rect::new(bx, addr.y, 12.0, addr.h);
                gfx.draw_text(
                    theme::icons::CHEVRON_RIGHT,
                    chev_r,
                    FontKey::Icon10,
                    pal.text_dim,
                    TextAlign::Center,
                );
                bx += 12.0;
            }
        }

        if addr_hov {
            let copy_r = Rect::new((bx + 4.0).min(addr.x + addr.w - 24.0), addr.y + 3.0, 20.0, 20.0);
            let chov = ui_hovered(app, copy_r);
            if chov {
                gfx.fill_rounded_rect(copy_r, 4.0, pal.bg_hover);
            }
            gfx.draw_text(
                theme::icons::COPY,
                copy_r,
                FontKey::Icon12,
                if chov { pal.text_primary } else { pal.text_muted },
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
    show_empty_bin: bool,
    show_connect_share: bool,
    show_connect_ftp: bool,
    show_sort: bool,
    show_view: bool,
    show_split: bool,
    show_preview: bool,
}

impl SubToolbarFit {
    fn compute(bar_w: f32, is_recycle: bool, is_net: bool) -> Self {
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
            show_empty_bin: true,
            show_connect_share: true,
            show_connect_ftp: true,
            show_sort: true,
            show_view: true,
            show_split: true,
            show_preview: true,
        };

        let drop_order: &[fn(&mut Self) -> Option<&mut bool>] = if is_recycle {
            &[
                |s| Some(&mut s.show_preview),
                |s| Some(&mut s.show_empty_bin),
                |s| Some(&mut s.show_split),
                |s| Some(&mut s.show_view),
                |s| Some(&mut s.show_sort),
                |s| Some(&mut s.show_restore),
            ]
        } else if is_net {
            &[
                |s| Some(&mut s.show_preview),
                |s| Some(&mut s.show_connect_ftp),
                |s| Some(&mut s.show_split),
                |s| Some(&mut s.show_view),
                |s| Some(&mut s.show_sort),
                |s| Some(&mut s.show_connect_share),
            ]
        } else {
            &[
                |s| Some(&mut s.show_preview),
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
                left += 76.0;
            }
        }

        let mut right = 28.0;
        if self.show_preview {
            right += 86.0;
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
        let has_zip = pane
            .primary_selected
            .as_ref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "zip" | "tar" | "gz" | "7z"))
            .unwrap_or(false);
        (has_sel, has_zip, pane.view_mode, pane.is_recycle_view, pane.is_network_view, !pane.visible_entries.is_empty())
    };
    let has_clip = crate::platform::has_clipboard_files();
    let fit = SubToolbarFit::compute(bar.w, is_recycle, is_net);

    app.anchor_new = Rect::default();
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
            if res_hov {
                gfx.fill_rounded_rect(res_r, 6.0, pal.bg_hover);
            }
            let rcol = if !has_sel { pal.text_dim } else if res_hov { pal.text_primary } else { pal.text_secondary };
            gfx.draw_text(theme::icons::SYNC, Rect::new(res_r.x + 8.0, res_r.y, 16.0, res_r.h), FontKey::Icon12, rcol, TextAlign::Center);
            gfx.draw_text("Restore", Rect::new(res_r.x + 28.0, res_r.y, 46.0, res_r.h), FontKey::Ui12, rcol, TextAlign::Left);
            if has_sel {
                push_hit(app, res_r, HitAction::ToolbarRestoreRecycle, CursorKind::Pointer, Some("Restore Selected"));
            }
            lx += res_r.w + 6.0;
        }
        if fit.show_empty_bin {
            let emp_r = Rect::new(lx, by, 134.0, bh);
            let emp_hov = has_entries && ui_hovered(app, emp_r);
            if emp_hov {
                gfx.fill_rounded_rect(emp_r, 6.0, theme::ACCENT_RED_BG);
            }
            let ecol = if !has_entries { pal.text_dim } else if emp_hov { theme::ACCENT_RED } else { pal.text_secondary };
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
            if con_hov {
                gfx.fill_rounded_rect(con_r, 6.0, pal.bg_hover);
            }
            let ccol = if con_hov { pal.text_primary } else { pal.text_secondary };
            gfx.draw_text(theme::icons::MAP_DRIVE, Rect::new(con_r.x + 8.0, con_r.y, 16.0, con_r.h), FontKey::Icon12, ccol, TextAlign::Center);
            gfx.draw_text("Connect Share", Rect::new(con_r.x + 28.0, con_r.y, 94.0, con_r.h), FontKey::Ui12, ccol, TextAlign::Left);
            push_hit(app, con_r, HitAction::OpenNetworkConnectModal, CursorKind::Pointer, Some("Connect UNC Network Share"));
            lx += con_r.w + 6.0;
        }
        if fit.show_connect_ftp {
            let ftp_r = Rect::new(lx, by, 148.0, bh);
            let ftp_hov = ui_hovered(app, ftp_r);
            if ftp_hov {
                gfx.fill_rounded_rect(ftp_r, 6.0, pal.bg_hover);
            }
            let fcol = if ftp_hov { pal.text_primary } else { pal.text_secondary };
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
                if hov {
                    gfx.fill_rounded_rect(r, 6.0, if danger { theme::ACCENT_RED_BG } else { pal.bg_hover });
                }
                gfx.draw_text(
                    icon,
                    r,
                    FontKey::Icon14,
                    if !enabled {
                        pal.text_dim
                    } else if hov && danger {
                        theme::ACCENT_RED
                    } else if hov {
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
            let ext_r = Rect::new(lx, by, 76.0, bh);
            let ext_hov = has_zip && ui_hovered(app, ext_r);
            if ext_hov {
                gfx.fill_rounded_rect(ext_r, 6.0, pal.bg_hover);
            }
            let ext_col = if !has_zip {
                pal.text_dim
            } else if ext_hov {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            gfx.draw_text(theme::icons::ARCHIVE, Rect::new(ext_r.x + 8.0, ext_r.y, 16.0, ext_r.h), FontKey::Icon12, ext_col, TextAlign::Center);
            gfx.draw_text("Extract", Rect::new(ext_r.x + 28.0, ext_r.y, 44.0, ext_r.h), FontKey::Ui12, ext_col, TextAlign::Left);
            if has_zip {
                push_hit(app, ext_r, HitAction::ToolbarExtract, CursorKind::Pointer, Some("Smart Extract"));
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
    if active {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_nav_active);
    } else if hov {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_hover);
    }
    let col = if active || hov { pal.text_primary } else { pal.text_secondary };
    gfx.draw_text(icon, Rect::new(r.x + 8.0, r.y, 16.0, r.h), FontKey::Icon12, col, TextAlign::Center);
    gfx.draw_text(label, Rect::new(r.x + 27.0, r.y, r.w - 42.0, r.h), FontKey::Ui12, col, TextAlign::Left);
    gfx.draw_text(
        theme::icons::CHEVRON_DOWN,
        Rect::new(r.x + r.w - 18.0, r.y, 12.0, r.h),
        FontKey::Icon10,
        if active || hov { pal.text_secondary } else { pal.text_muted },
        TextAlign::Center,
    );
}

fn draw_toolbar_toggle_btn(app: &VelumApp, gfx: &Renderer, r: Rect, icon: &str, label: &str, active: bool, pal: &Palette) {
    let hov = ui_hovered(app, r);
    if active {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_nav_active);
    } else if hov {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_hover);
    }
    let col = if active || hov { pal.text_primary } else { pal.text_secondary };
    gfx.draw_text(icon, Rect::new(r.x + 8.0, r.y, 16.0, r.h), FontKey::Icon12, col, TextAlign::Center);
    gfx.draw_text(label, Rect::new(r.x + 28.0, r.y, r.w - 34.0, r.h), FontKey::Ui12, col, TextAlign::Left);
}

fn draw_toolbar_icon_btn(app: &VelumApp, gfx: &Renderer, r: Rect, icon: &str, active: bool, pal: &Palette) {
    let hov = ui_hovered(app, r);
    if active {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_nav_active);
    } else if hov {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_hover);
    }
    gfx.draw_text(
        icon,
        r,
        FontKey::Icon14,
        if active || hov { pal.text_primary } else { pal.text_secondary },
        TextAlign::Center,
    );
}

fn draw_dual_pane_icon_btn(app: &VelumApp, gfx: &Renderer, r: Rect, active: bool, vertical: bool, pal: &Palette) {
    let hov = ui_hovered(app, r);
    if active {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_nav_active);
    } else if hov {
        gfx.fill_rounded_rect(r, 6.0, pal.bg_hover);
    }
    let col = if active || hov { pal.text_primary } else { pal.text_secondary };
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
        if active || hov { pal.text_secondary } else { pal.text_muted },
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
        let is_drag_dest = app
            .file_drag
            .as_ref()
            .filter(|d| d.active && d.src_pane != pane_idx)
            .is_some_and(|d| {
                let p = &app.panes[pane_idx];
                outer.contains(app.mouse_x, app.mouse_y)
                    && !p.is_home_view
                    && !p.is_recycle_view
                    && !p.is_network_view
                    && !p.is_cloud_view
                    && !p.is_search_mode
                    && p.ftp.is_none()
                    && !crate::app::is_drag_target_forbidden(&d.paths, &p.dir)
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
    let hud_h = if has_batch_hud {
        if content_rect.w < 560.0 { 96.0 } else { 70.0 }
    } else {
        0.0
    };
    let view_rect = if hud_h > 0.0 {
        Rect::new(content_rect.x, content_rect.y, content_rect.w, (content_rect.h - hud_h).max(60.0))
    } else {
        content_rect
    };

    push_hit(app, content_rect, HitAction::PaneBackground(pane_idx), CursorKind::Arrow, None);
    gfx.push_clip(content_rect);

    if app.panes[pane_idx].is_home_view && !app.panes[pane_idx].is_search_mode {
        draw_home_pane(app, gfx, content_rect, pane_idx, pal);
    } else if app.panes[pane_idx].is_cloud_view {
        draw_cloud_pane(app, gfx, content_rect, pane_idx, pal);
    } else if app.panes[pane_idx].is_network_view && app.panes[pane_idx].network_container.is_none() {
        draw_network_pane(app, gfx, content_rect, pane_idx, pal);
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
        let drop = app.resolve_drop_target_for_paths(&ed.paths, None, ed.x, ed.y, ed.ctrl_held);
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

    let pane_view = app.panes[pane_idx].view_mode;
    let is_recycle = app.panes[pane_idx].is_recycle_view;
    let is_search = app.panes[pane_idx].is_search_mode;
    let has_git = app.panes[pane_idx].git.is_some();
    let git_mode = app.panes[pane_idx].git_mode && has_git && !is_recycle && !is_search;
    let show_git_cols = !git_mode && !is_search && has_git && pane_view == ViewMode::Details && rect.w > 720.0;
    let has_tags = app.show_tags && app.panes[pane_idx].visible_entries.iter().any(|e| e.tag.is_some());

    let x_pad = 16.0;
    let usable = (rect.w - x_pad * 2.0 - 10.0).max(200.0);
    let (mut w_name, w_tag, w_commit, w_author, w_sha, w_mod, w_type, mut w_size) = if git_mode {
        if usable >= 680.0 {
            (usable * 0.25, 0.0, usable * 0.36, usable * 0.16, usable * 0.13, 0.0, 0.0, usable * 0.10)
        } else if usable >= 460.0 {
            (usable * 0.28, 0.0, usable * 0.38, usable * 0.18, usable * 0.16, 0.0, 0.0, 0.0)
        } else {
            (usable * 0.45, 0.0, usable * 0.55, 0.0, 0.0, 0.0, 0.0, 0.0)
        }
    } else if usable < 260.0 {
        (usable, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    } else if usable < 360.0 {
        (usable * 0.72, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, usable * 0.28)
    } else if is_recycle || is_search {
        (usable * 0.28, 0.0, usable * 0.30, 0.0, 0.0, usable * 0.16, usable * 0.14, usable * 0.12)
    } else if show_git_cols {
        (
            usable * 0.28,
            if has_tags { usable * 0.09 } else { 0.0 },
            usable * 0.27,
            0.0,
            0.0,
            usable * 0.14,
            usable * 0.12,
            usable * 0.10,
        )
    } else if has_tags {
        (usable * 0.34, usable * 0.14, 0.0, 0.0, 0.0, usable * 0.20, usable * 0.16, usable * 0.16)
    } else if usable < 460.0 {
        (usable * 0.54, 0.0, 0.0, 0.0, 0.0, usable * 0.26, 0.0, usable * 0.20)
    } else {
        (usable * 0.44, 0.0, 0.0, 0.0, 0.0, usable * 0.24, usable * 0.16, usable * 0.16)
    };
    let show_cloud_col = !is_recycle
        && !git_mode
        && (app.cloud_drive_for_path(&app.panes[pane_idx].dir).is_some()
            || app.panes[pane_idx]
                .visible_entries
                .iter()
                .any(|e| e.cloud_state != crate::fs::CloudSyncState::None));
    let w_cloud = if show_cloud_col && usable >= 460.0 { 44.0 } else { 0.0 };
    if w_cloud > 0.0 && w_name > 120.0 {
        w_name = (w_name - w_cloud).max(96.0);
    }
    if !app.show_file_sizes && w_size > 0.0 {
        w_name += w_size;
        w_size = 0.0;
    }

    let mut hx = rect.x + x_pad;
    let sort_by = app.panes[pane_idx].sort_by;
    let sort_asc = app.panes[pane_idx].sort_asc;

    let draw_hdr = |app: &mut VelumApp, label: &str, w: f32, col_sort: Option<SortBy>, align: TextAlign, x: &mut f32| {
        if w <= 0.0 {
            return;
        }
        let r = Rect::new(*x, hdr_r.y, w, hdr_r.h);
        let suffix = match col_sort {
            Some(s) if s == sort_by => if sort_asc { " ↑" } else { " ↓" },
            _ => "",
        };
        gfx.draw_text(&format!("{label}{suffix}"), r, FontKey::Ui11, pal.text_dim, align);
        if let Some(s) = col_sort {
            push_hit(app, r, HitAction::SortColumnHeader(s), CursorKind::Pointer, None);
        }
        *x += w;
    };

    draw_hdr(app, "Name", w_name, Some(SortBy::Name), TextAlign::Left, &mut hx);
    if w_tag > 0.0 {
        draw_hdr(app, "Tag", w_tag, None, TextAlign::Left, &mut hx);
    }
    if git_mode {
        draw_hdr(app, "Message", w_commit, None, TextAlign::Left, &mut hx);
        draw_hdr(app, "Author", w_author, None, TextAlign::Left, &mut hx);
        draw_hdr(app, "Commit SHA", w_sha, None, TextAlign::Left, &mut hx);
    } else if w_commit > 0.0 {
        let mid_hdr = if is_recycle {
            "Original location"
        } else if is_search {
            "Location"
        } else {
            "Last commit"
        };
        draw_hdr(app, mid_hdr, w_commit, None, TextAlign::Left, &mut hx);
    }
    if w_mod > 0.0 {
        let mod_hdr = if app.panes[pane_idx].is_recycle_view { "Date deleted" } else { "Date modified" };
        draw_hdr(app, mod_hdr, w_mod, Some(SortBy::Modified), TextAlign::Left, &mut hx);
    }
    draw_hdr(app, "Type", w_type, Some(SortBy::Type), TextAlign::Left, &mut hx);
    if w_cloud > 0.0 {
        draw_hdr(app, "Status", w_cloud, None, TextAlign::Center, &mut hx);
    }
    draw_hdr(app, "Size", w_size, Some(SortBy::Size), TextAlign::Right, &mut hx);

    let body = Rect::new(rect.x, rect.y + header_h, rect.w, (rect.h - header_h).max(0.0));
    let total_items = app.panes[pane_idx].visible_entries.len();

    if total_items == 0 {
        if app.panes[pane_idx].is_network_view && !app.panes[pane_idx].loading {
            draw_network_empty_state(app, gfx, body, pane_idx, pal);
            return;
        }
        let msg = if app.panes[pane_idx].loading {
            if app.panes[pane_idx].ftp.is_some() {
                "Connecting to FTP server..."
            } else if app.panes[pane_idx].is_search_mode {
                if app.panes[pane_idx].is_home_view {
                    "Searching This PC..."
                } else {
                    "Searching..."
                }
            } else {
                "Loading..."
            }
        } else if app.panes[pane_idx].is_recycle_view {
            "Recycle Bin is empty"
        } else if app.panes[pane_idx].is_search_mode {
            "No matching items found"
        } else {
            "This folder is empty"
        };
        gfx.draw_text(msg, body, FontKey::Ui13, pal.text_dim, TextAlign::Center);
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
    for disp in visible_iter {
        let (idx, y) = match disp {
            ListDisplayRow::Header { group, collapsed, y } => {
                draw_date_group_header(app, gfx, body, x_pad, body.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                continue;
            }
            ListDisplayRow::Entry { idx, y } => (idx, body.y + y - scroll_y),
        };
        let row_r = Rect::new(body.x + 8.0, y + 1.0, body.w - 16.0, row_h - 2.0);
        let entry = app.panes[pane_idx].visible_entries[idx].clone();
        ensure_icon_for_entry(app, &entry, false);

        let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
        let is_hov = ui_hovered(app, row_r);
        let drag_active = active_drag_info(app).is_some();
        let is_drop_dir = is_drag_drop_target(app, row_r, &entry.path, entry.is_dir);

        if is_drop_dir {
            gfx.fill_rounded_rect(row_r, 6.0, pal.selection_fill);
            gfx.stroke_rounded_rect(row_r, 6.0, pal.border_focus, 1.2);
        } else if is_sel {
            gfx.fill_rounded_rect(row_r, 6.0, pal.bg_selected);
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

        let mut cx = body.x + x_pad;
        let icon_r = Rect::new(cx, row_r.y, list_icon_side + 2.0, row_r.h);
        draw_entry_icon(app, gfx, &entry, icon_r, list_icon_side, pal);

        let git_badge = git_state_for_entry(&app.panes[pane_idx], &entry);
        let badge_w = if git_badge.is_some() { 18.0 } else { 0.0 };
        let name_r = Rect::new(cx + 10.0 + list_icon_side, row_r.y, (w_name - 18.0 - list_icon_side - badge_w).max(30.0), row_r.h);

        let renaming_here = app
            .inline_rename
            .as_ref()
            .map(|ir| ir.pane_id == pane_idx && ir.path == entry.path)
            .unwrap_or(false);
        if renaming_here {
            let box_r = Rect::new(name_r.x - 4.0, row_r.y + 3.0, name_r.w + 8.0, row_r.h - 6.0);
            gfx.fill_rounded_rect(box_r, 4.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 4.0, pal.border_focus, 1.0);
            if let Some(ref mut ir) = app.inline_rename {
                ir.input.draw(gfx, name_r, FontKey::Ui13, pal);
            }
        } else if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
            draw_inline_batch_preview(gfx, name_r, FontKey::Ui13, &prev, false, pal);
        } else {
            let label = display_entry_name(&entry, app.show_extensions, false);
            let search_q = app.search_input.text.trim();
            if is_search && !search_q.is_empty() {
                draw_text_highlighted(
                    gfx,
                    label,
                    search_q,
                    name_r,
                    FontKey::Ui13,
                    if is_sel { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                    app.settings.selection_accent.swatch_color(pal.is_dark),
                    pal.is_dark,
                );
            } else {
                gfx.draw_text(
                    label,
                    name_r,
                    FontKey::Ui13,
                    if is_sel { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                );
            }
        }

        if let Some(st) = git_badge {
            let br = Rect::new(cx + w_name - 24.0, row_r.y, 16.0, row_r.h);
            gfx.draw_text(st.short_badge(), br, FontKey::Mono11, git_state_color(st), TextAlign::Center);
        }
        cx += w_name;

        if w_tag > 0.0 {
            if let Some(tag) = entry.tag {
                let tag_r = Rect::new(cx, row_r.y, w_tag - 8.0, row_r.h);
                let dot_r = Rect::new(cx, row_r.y + (row_r.h - 8.0) * 0.5, 8.0, 8.0);
                gfx.fill_rounded_rect(dot_r, 4.0, tag.color());
                gfx.draw_text(tag.name(), Rect::new(cx + 14.0, row_r.y, tag_r.w - 14.0, row_r.h), FontKey::Ui115, pal.text_secondary, TextAlign::Left);
            }
            cx += w_tag;
        }

        if git_mode {
            if let Some(meta) = app.panes[pane_idx].git.as_ref().and_then(|g| g.commits.get(&entry.path)) {
                gfx.draw_text(
                    &meta.message,
                    Rect::new(cx, row_r.y, (w_commit - 12.0).max(20.0), row_r.h),
                    FontKey::Ui12,
                    pal.text_body,
                    TextAlign::Left,
                );
                if w_author > 0.0 {
                    gfx.draw_text(
                        &meta.author,
                        Rect::new(cx + w_commit, row_r.y, (w_author - 10.0).max(20.0), row_r.h),
                        FontKey::Ui12,
                        pal.text_muted,
                        TextAlign::Left,
                    );
                }
                if w_sha > 0.0 {
                    gfx.draw_text(
                        &meta.sha,
                        Rect::new(cx + w_commit + w_author, row_r.y, (w_sha - 8.0).max(20.0), row_r.h),
                        FontKey::Mono11,
                        pal.text_muted,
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
                    pal.text_muted,
                    TextAlign::Left,
                );
            } else if let Some(meta) = app.panes[pane_idx].git.as_ref().and_then(|g| g.commits.get(&entry.path)) {
                let sha_r = Rect::new(cx, row_r.y, 58.0, row_r.h);
                gfx.draw_text(&meta.sha, sha_r, FontKey::Mono11, pal.text_muted, TextAlign::Left);
                let msg_r = Rect::new(cx + 60.0, row_r.y, (w_commit - 68.0).max(20.0), row_r.h);
                gfx.draw_text(
                    &format!("{} · {}", meta.message, meta.author),
                    msg_r,
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );
            }
            cx += w_commit;
        }

        if w_mod > 0.0 {
            gfx.draw_text(&entry.modified_label, Rect::new(cx, row_r.y, w_mod - 8.0, row_r.h), FontKey::Ui12, pal.text_muted, TextAlign::Left);
            cx += w_mod;
        }

        if w_type > 0.0 {
            let kind_lbl = if entry.is_dir { "Folder" } else if !entry.ext.is_empty() { &entry.ext } else { entry.kind.label() };
            gfx.draw_text(kind_lbl, Rect::new(cx, row_r.y, w_type - 8.0, row_r.h), FontKey::Ui12, pal.text_muted, TextAlign::Left);
            cx += w_type;
        }

        if w_cloud > 0.0 {
            let sr = Rect::new(cx, row_r.y, w_cloud, row_r.h);
            match entry.cloud_state {
                crate::fs::CloudSyncState::OnlineOnly => {
                    gfx.draw_text(theme::icons::CLOUD, sr, FontKey::Icon12, pal.text_muted, TextAlign::Center);
                }
                crate::fs::CloudSyncState::AlwaysLocal => {
                    gfx.draw_text(theme::icons::CHECK, sr, FontKey::Icon12, theme::ACCENT_GREEN, TextAlign::Center);
                }
                crate::fs::CloudSyncState::LocallyAvailable => {
                    gfx.draw_text(theme::icons::CHECK, sr, FontKey::Icon12, pal.text_dim, TextAlign::Center);
                }
                crate::fs::CloudSyncState::None => {}
            }
            cx += w_cloud;
        }

        if w_size > 0.0 {
            let size_str: String = if entry.is_dir {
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
            gfx.draw_text(&size_str, Rect::new(cx, row_r.y, w_size, row_r.h), FontKey::Ui12, pal.text_muted, TextAlign::Right);
        }

        let push_row_clipped = row_r.y + row_r.h > body.y && row_r.y < body.y + body.h;
        if push_row_clipped {
            let cy0 = row_r.y.max(body.y);
            let cy1 = (row_r.y + row_r.h).min(body.y + body.h);
            let clipped_r = Rect::new(row_r.x, cy0, row_r.w, (cy1 - cy0).max(0.0));
            push_hit(app, clipped_r, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
        }
    }
    gfx.pop_clip();

    draw_scrollbar(gfx, body, content_h, scroll_y, pal);
}

fn draw_grid_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let entries_len = app.panes[pane_idx].visible_entries.len();
    if entries_len == 0 {
        if app.panes[pane_idx].is_network_view && !app.panes[pane_idx].loading {
            draw_network_empty_state(app, gfx, rect, pane_idx, pal);
            return;
        }
        let msg = if app.panes[pane_idx].loading {
            if app.panes[pane_idx].ftp.is_some() { "Connecting to FTP server..." } else { "Loading..." }
        } else {
            "This folder is empty"
        };
        gfx.draw_text(msg, rect, FontKey::Ui13, pal.text_dim, TextAlign::Center);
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
        let entry = app.panes[pane_idx].visible_entries[idx].clone();
        ensure_icon_for_entry_px(app, &entry, icon_px);

        let is_sel = app.panes[pane_idx].selected.contains(&entry.path);
        let is_hov = ui_hovered(app, card);
        let drag_active = active_drag_info(app).is_some();
        let is_drop_dir = is_drag_drop_target(app, card, &entry.path, entry.is_dir);

        if is_drop_dir {
            gfx.fill_rounded_rect(card, 8.0, pal.selection_fill);
            gfx.stroke_rounded_rect(card, 8.0, pal.border_focus, 1.4);
        } else if is_sel {
            gfx.fill_rounded_rect(card, 8.0, pal.bg_grid_selected);
            gfx.stroke_rounded_rect(card, 8.0, pal.border_selected, 1.0);
        } else if is_hov && !drag_active {
            gfx.fill_rounded_rect(card, 8.0, pal.bg_hover);
            if !matches!(view_mode, ViewMode::SmallIcons) {
                gfx.stroke_rounded_rect(card, 8.0, pal.border_subtle, 1.0);
            }
        }

        let label = display_entry_name(&entry, app.show_extensions, is_search);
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

        if matches!(view_mode, ViewMode::SmallIcons) {
            let icon_box = Rect::new(card.x + 8.0, card.y + (card.h - 20.0) * 0.5, 20.0, 20.0);
            draw_entry_icon_px(app, gfx, &entry, icon_box, icon_side, icon_px, pal);
            let name_r = Rect::new(card.x + 34.0, card.y, (card.w - 42.0).max(20.0), card.h);
            if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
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
                        if is_sel { pal.text_primary } else { pal.text_body },
                        TextAlign::Left,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(
                        label,
                        name_r,
                        FontKey::Ui125,
                        if is_sel { pal.text_primary } else { pal.text_body },
                        TextAlign::Left,
                    );
                }
            }
        } else if matches!(view_mode, ViewMode::Tiles) {
            let icon_box = Rect::new(card.x + 12.0, card.y + (card.h - 42.0) * 0.5, 42.0, 42.0);
            draw_entry_icon_px(app, gfx, &entry, icon_box, icon_side, icon_px, pal);
            let tx = card.x + 64.0;
            let tw = (card.w - 74.0).max(40.0);
            let name_r = Rect::new(tx, card.y + 12.0, tw, 18.0);
            if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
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
                        if is_sel { pal.text_primary } else { pal.text_body },
                        TextAlign::Left,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(label, name_r, FontKey::Ui125, if is_sel { pal.text_primary } else { pal.text_body }, TextAlign::Left);
                }
            }
            gfx.draw_text(&sub, Rect::new(tx, card.y + 33.0, tw, 16.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);
        } else {
            let box_side = (icon_side + 6.0).min(card.w - 16.0);
            let icon_box = Rect::new(card.x + (card.w - box_side) * 0.5, card.y + 12.0, box_side, box_side);
            draw_entry_icon_px(app, gfx, &entry, icon_box, icon_side, icon_px, pal);
            match entry.cloud_state {
                crate::fs::CloudSyncState::OnlineOnly => {
                    let br = Rect::new(card.x + card.w - 22.0, card.y + 6.0, 14.0, 14.0);
                    gfx.draw_text(theme::icons::CLOUD, br, FontKey::Icon10, pal.text_muted, TextAlign::Center);
                }
                crate::fs::CloudSyncState::AlwaysLocal => {
                    let br = Rect::new(card.x + card.w - 22.0, card.y + 6.0, 14.0, 14.0);
                    gfx.draw_text(theme::icons::CHECK, br, FontKey::Icon10, theme::ACCENT_GREEN, TextAlign::Center);
                }
                _ => {}
            }

            let text_y = icon_box.y + box_side + 6.0;
            let name_r = Rect::new(card.x + 8.0, text_y, card.w - 16.0, 18.0);
            if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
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
                        if is_sel { pal.text_primary } else { pal.text_body },
                        TextAlign::Center,
                        app.settings.selection_accent.swatch_color(pal.is_dark),
                        pal.is_dark,
                    );
                } else {
                    gfx.draw_text(label, name_r, FontKey::Ui125, if is_sel { pal.text_primary } else { pal.text_body }, TextAlign::Center);
                }
            }

            let sub_r = Rect::new(card.x + 8.0, text_y + 19.0, card.w - 16.0, 16.0);
            gfx.draw_text(&sub, sub_r, FontKey::Ui11, pal.text_dim, TextAlign::Center);
        }

        if card.y + card.h > rect.y && card.y < rect.y + rect.h {
            let cy0 = card.y.max(rect.y);
            let cy1 = (card.y + card.h).min(rect.y + rect.h);
            let clipped_card = Rect::new(card.x, cy0, card.w, (cy1 - cy0).max(0.0));
            push_hit(app, clipped_card, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
        }
    }
    gfx.pop_clip();

    draw_scrollbar(gfx, rect, content_h, scroll_y, pal);
}

fn draw_content_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
    let entries_len = app.panes[pane_idx].visible_entries.len();
    if entries_len == 0 {
        let msg = if app.panes[pane_idx].loading { "Loading..." } else { "This folder is empty" };
        gfx.draw_text(msg, rect, FontKey::Ui13, pal.text_dim, TextAlign::Center);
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
    for disp in visible_rows {
        let (idx, y) = match disp {
            ContentRow::Header { group, collapsed, y } => {
                draw_date_group_header(app, gfx, rect, pad_x, rect.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                continue;
            }
            ContentRow::Entry { idx, y } => (idx, rect.y + y - scroll_y),
        };
        let row_r = Rect::new(rect.x + pad_x, y + 2.0, (rect.w - pad_x * 2.0 - 8.0).max(160.0), row_h - 4.0);
        let entry = app.panes[pane_idx].visible_entries[idx].clone();
        ensure_icon_for_entry_px(app, &entry, 64);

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

        let c_side = (34.0 * app.settings.icon_size.scale()).clamp(26.0, 42.0);
        let icon_box = Rect::new(row_r.x + 10.0, row_r.y + (row_r.h - c_side) * 0.5, c_side, c_side);
        draw_entry_icon_px(app, gfx, &entry, icon_box, c_side, 64, pal);

        let label = display_entry_name(&entry, app.show_extensions, is_search);
        let left_x = row_r.x + 56.0;
        let right_w = 180.0;
        let left_w = (row_r.w - 64.0 - right_w).max(80.0);
        let name_r = Rect::new(left_x, row_r.y + 6.0, left_w, 18.0);
        if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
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
                    if is_sel { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                    app.settings.selection_accent.swatch_color(pal.is_dark),
                    pal.is_dark,
                );
            } else {
                gfx.draw_text(label, name_r, FontKey::Ui13, if is_sel { pal.text_primary } else { pal.text_body }, TextAlign::Left);
            }
        }
        let kind_str = if entry.is_dir { "File folder".to_string() } else { entry.kind.label().to_string() };
        gfx.draw_text(&kind_str, Rect::new(left_x, row_r.y + 26.0, left_w, 16.0), FontKey::Ui11, pal.text_muted, TextAlign::Left);

        let right_x = row_r.x + row_r.w - right_w - 12.0;
        gfx.draw_text(&entry.modified_label, Rect::new(right_x, row_r.y + 6.0, right_w, 18.0), FontKey::Ui115, pal.text_muted, TextAlign::Right);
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
        gfx.draw_text(&sz_txt, Rect::new(right_x, row_r.y + 26.0, right_w, 16.0), FontKey::Ui11, pal.text_dim, TextAlign::Right);

        push_hit(app, row_r, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
    }
    gfx.pop_clip();
    draw_scrollbar(gfx, rect, content_h, scroll_y, pal);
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
    let mut content_h = 84.0;
    if conn_rows > 0 {
        content_h += 24.0 + conn_rows as f32 * 52.0 + 24.0;
    }
    if avail_rows > 0 {
        content_h += 24.0 + avail_rows as f32 * row_h;
    }
    content_h += 30.0;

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
                    if !info.path.is_dir() {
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
                push_hit(app, row_r, HitAction::CloudOpenDownload(spec_idx), CursorKind::Pointer, Some("Open download page"));
            }
        }
    }

    draw_scrollbar(gfx, rect, content_h, scroll_y, pal);
}

fn draw_home_pane(app: &mut VelumApp, gfx: &Renderer, rect: Rect, pane_idx: usize, pal: &Palette) {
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
        if is_pinned_in_quick_access(&app.places, &app.settings, &path) && path.is_dir() {
            qa_items.push((label.into(), "Stored locally".into(), icon_key.into(), path, true));
        }
    }
    if let Some(ref repos) = app.places.repos {
        if is_pinned_in_quick_access(&app.places, &app.settings, repos) && repos.is_dir() {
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
        if custom.is_dir()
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
                    let drag_active = active_drag_info(app).is_some();
                    let is_drop_dir = is_drag_drop_dir(app, card, path);
                    if is_drop_dir {
                        gfx.fill_rounded_rect(card, 8.0, pal.selection_fill);
                        gfx.stroke_rounded_rect(card, 8.0, pal.border_focus, 1.3);
                    } else if is_sel {
                        gfx.fill_rounded_rect(card, 8.0, pal.bg_selected);
                        gfx.stroke_rounded_rect(card, 8.0, pal.border_selected, 1.0);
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

                    push_hit(app, card, HitAction::HomeItem { pane_id: pane_idx, path: path.clone() }, CursorKind::Pointer, Some("Double-click to open"));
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

                    push_hit(app, card, HitAction::HomeItem { pane_id: pane_idx, path: d.path.clone() }, CursorKind::Pointer, Some("Double-click to open"));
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
            for idx in 0..recent_len {
                let ry = cy + idx as f32 * row_h;
                if ry + row_h < rect.y {
                    continue;
                }
                if ry > rect.y + rect.h {
                    break;
                }
                let entry = app.panes[pane_idx].visible_entries[idx].clone();
                ensure_icon_for_entry(app, &entry, false);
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

                let hx = rect.x + x_pad;
                let icon_r = Rect::new(hx, row_r.y, 20.0, row_r.h);
                draw_entry_icon(app, gfx, &entry, icon_r, 18.0, pal);
                let recent_label = display_entry_name(&entry, app.show_extensions, false);
                gfx.draw_text(
                    recent_label,
                    Rect::new(hx + 28.0, row_r.y, (w_name - 36.0).max(40.0), row_r.h),
                    FontKey::Ui13,
                    if is_sel { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &entry.display_rel,
                    Rect::new(hx + w_name, row_r.y, (w_loc - 8.0).max(30.0), row_r.h),
                    FontKey::Ui12,
                    pal.text_muted,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &entry.modified_label,
                    Rect::new(hx + w_name + w_loc, row_r.y, (w_mod - 8.0).max(30.0), row_r.h),
                    FontKey::Ui12,
                    pal.text_muted,
                    TextAlign::Left,
                );
                if w_size > 0.0 {
                    gfx.draw_text(
                        &entry.size_label,
                        Rect::new(hx + w_name + w_loc + w_mod, row_r.y, w_size, row_r.h),
                        FontKey::Ui12,
                        pal.text_muted,
                        TextAlign::Right,
                    );
                }
                push_hit(app, row_r, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, None);
            }
        }
    }

    draw_scrollbar(gfx, rect, total_h, scroll_y, pal);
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
    if app.panes[pane_idx].miller_scroll_x > max_sx {
        app.panes[pane_idx].miller_scroll_x = max_sx;
    }
    let sx = app.panes[pane_idx].miller_scroll_x;

    for col_idx in 0..num_cols {
        let cx = rect.x + col_idx as f32 * col_w - sx;
        if cx + col_w < rect.x || cx > rect.x + rect.w {
            continue;
        }
        let col_rect = Rect::new(cx, rect.y, col_w, rect.h);
        gfx.draw_line(
            col_rect.x + col_rect.w - 0.5,
            col_rect.y,
            col_rect.x + col_rect.w - 0.5,
            col_rect.y + col_rect.h,
            pal.border_subtle,
            1.0,
        );

        let col = &app.panes[pane_idx].miller_cols[col_idx];
        let count = col.entries.len();
        let scroll_y = col.scroll_y;
        let sel_idx = col.selected;
        let use_miller_groups = col_idx + 1 == num_cols
            && app.panes[pane_idx].group_by == GroupBy::Date
            && !app.panes[pane_idx].is_search_mode
            && col.dir == app.panes[pane_idx].dir
            && app.panes[pane_idx].date_groups.last().map(|&(_, _, e)| e) == Some(count);
        let grp_hdr_h = 26.0_f32;

        enum MillerItem {
            Header { group: DateGroup, collapsed: bool, y: f32 },
            Entry { row_idx: usize, y: f32 },
        }

        let visible_miller: Vec<MillerItem> = if use_miller_groups {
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
            let last = (first + ((rect.h / row_h).ceil() as usize) + 2).min(count);
            (first..last)
                .map(|row_idx| MillerItem::Entry { row_idx, y: 4.0 + row_idx as f32 * row_h })
                .collect()
        };

        gfx.push_clip(col_rect);
        for item in visible_miller {
            let (row_idx, ry) = match item {
                MillerItem::Header { group, collapsed, y } => {
                    draw_date_group_header(app, gfx, col_rect, 12.0, col_rect.y + y - scroll_y, grp_hdr_h, pane_idx, group, collapsed, pal);
                    continue;
                }
                MillerItem::Entry { row_idx, y } => (row_idx, col_rect.y + y - scroll_y),
            };
            let entry = app.panes[pane_idx].miller_cols[col_idx].entries[row_idx].clone();
            ensure_icon_for_entry(app, &entry, false);
            let row_r = Rect::new(col_rect.x + 6.0, ry, col_rect.w - 12.0, row_h - 2.0);
            let is_sel = sel_idx == Some(row_idx);
            let is_hov = ui_hovered(app, row_r);
            if is_sel {
                gfx.fill_rounded_rect(row_r, 6.0, pal.bg_selected);
            } else if is_hov {
                gfx.fill_rounded_rect(row_r, 6.0, pal.bg_hover);
            }

            let icon_r = Rect::new(row_r.x + 6.0, row_r.y, 16.0, row_r.h);
            draw_entry_icon(app, gfx, &entry, icon_r, 16.0, pal);

            let right_pad = if entry.is_dir { 20.0 } else { 8.0 };
            let name_r = Rect::new(row_r.x + 26.0, row_r.y, (row_r.w - 26.0 - right_pad).max(20.0), row_r.h);
            let miller_label = display_entry_name(&entry, app.show_extensions, false);
            if let Some(prev) = batch_preview_for_path(app, pane_idx, &entry.path) {
                draw_inline_batch_preview(gfx, name_r, FontKey::Ui125, &prev, false, pal);
            } else {
                gfx.draw_text(
                    miller_label,
                    name_r,
                    FontKey::Ui125,
                    if is_sel { pal.text_primary } else { pal.text_body },
                    TextAlign::Left,
                );
            }
            if entry.is_dir {
                gfx.draw_text(
                    theme::icons::CHEVRON_RIGHT,
                    Rect::new(row_r.x + row_r.w - 18.0, row_r.y, 14.0, row_r.h),
                    FontKey::Icon10,
                    if is_sel { pal.text_body } else { pal.text_dim },
                    TextAlign::Center,
                );
            }
            push_hit(
                app,
                row_r,
                HitAction::MillerRow {
                    pane_id: pane_idx,
                    col_idx,
                    row_idx,
                },
                CursorKind::Pointer,
                None,
            );
        }
        gfx.pop_clip();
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

    let is_pdf_file = e.cloud_state != crate::fs::CloudSyncState::OnlineOnly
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
        let max_scroll = (total_pages_h - view_h_est).max(0.0);
        app.preview.pdf_scroll_y = app.preview.pdf_scroll_y.clamp(0.0, max_scroll);
        let scroll_y = app.preview.pdf_scroll_y;

        let current_page = page_rects
            .iter()
            .find(|&&(_, py, ph)| py + ph > scroll_y + view_h_est * 0.25)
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
        app.preview.pdf_scroll_y = app.preview.pdf_scroll_y.clamp(0.0, max_scroll);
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

        draw_scrollbar(gfx, view_r, total_pages_h, scroll_y, pal);
        gfx.pop_clip();
        return;
    }

    match app.preview.data.as_ref() {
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
            let shown = lines.len().clamp(2, 11);
            let box_h = shown as f32 * 15.5 + 20.0;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            gfx.push_clip(box_r.inset(12.0, 10.0));
            let mut ly = box_r.y + 10.0;
            for line in lines.iter().take(11) {
                gfx.draw_text(
                    line,
                    Rect::new(box_r.x + 12.0, ly, box_r.w - 24.0, 15.0),
                    FontKey::Mono11,
                    pal.text_secondary,
                    TextAlign::Left,
                );
                ly += 15.5;
            }
            gfx.pop_clip();
            y += box_h + 16.0;
        }
        Some(QuickPreviewData::Archive { entries, .. }) => {
            let shown = entries.len().clamp(1, 10);
            let box_h = shown as f32 * 16.0 + 20.0;
            let box_r = Rect::new(rect.x + pad, y, inner_w, box_h);
            gfx.fill_rounded_rect(box_r, 8.0, pal.bg_grid_card);
            gfx.push_clip(box_r.inset(12.0, 10.0));
            let mut ly = box_r.y + 10.0;
            for ze in entries.iter().take(10) {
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
                ly += 16.0;
            }
            gfx.pop_clip();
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
            let hov = ui_hovered(app, btn_r);
            gfx.fill_rounded_rect(btn_r, 6.0, if hov { pal.bg_selected } else { pal.bg_hover });
            gfx.stroke_rounded_rect(btn_r, 6.0, pal.border_subtle, 1.0);
            gfx.draw_text("Download", btn_r, FontKey::Ui12, pal.text_primary, TextAlign::Center);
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
    rows.push(("Modified", e.modified_label.clone()));
    if e.cloud_state != crate::fs::CloudSyncState::None {
        rows.push(("Status", e.cloud_state.label().to_string()));
    }
    if let Some(parent_name) = e.path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
        if !parent_name.is_empty() {
            rows.push(("Where", parent_name.to_string()));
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
}

fn draw_status_bar(app: &mut VelumApp, gfx: &Renderer, bar: Rect, pal: &Palette) {
    gfx.fill_rect(bar, pal.bg_status_bar);
    gfx.draw_line(bar.x, bar.y + 0.5, bar.x + bar.w, bar.y + 0.5, pal.border_subtle, 1.0);
    push_hit(app, bar, HitAction::ToolbarBackground, CursorKind::Arrow, None);

    let (total, sel_count, sel_bytes, git_opt) = {
        let pane = app.active_pane();
        let total = pane.visible_entries.len();
        let sel_count = pane.selected.len();
        let sel_bytes: u64 = if sel_count > 0 {
            pane.visible_entries
                .iter()
                .filter(|e| pane.selected.contains(&e.path))
                .map(|e| e.size)
                .sum()
        } else {
            0
        };
        (total, sel_count, sel_bytes, pane.git.clone())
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
    if term_hov {
        gfx.fill_rounded_rect(term_r, 5.0, pal.bg_hover);
    }
    let term_col = if term_hov { pal.text_primary } else { pal.text_secondary };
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
        if git_mode_on || menu_open || hov {
            gfx.fill_rounded_rect(br, 5.0, pal.bg_hover);
        }
        if git_mode_on {
            gfx.fill_rect(
                Rect::new(br.x + 8.0, br.y + br.h - 1.5, br.w - 16.0, 1.0),
                pal.text_secondary.with_alpha(0.65),
            );
        }
        let icon_col = if git_mode_on || menu_open || hov { pal.text_primary } else { pal.text_secondary };
        let text_col = if git_mode_on || menu_open || hov { pal.text_primary } else { pal.text_secondary };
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
        fn verb(v: &crate::fs::shell_verbs::ShellVerb, target: PathBuf) -> Self {
            Self {
                dot: None,
                icon: Some(theme::icons::OPEN_NEW_WINDOW),
                icon_bmp: Some(v.icon_key.clone()),
                icon_color: None,
                label: v.label.clone(),
                right: "",
                action: HitAction::CtxShellVerb { verb_id: v.id.clone(), target },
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
        let verbs = app.shell_verbs.verbs_for_target(&target);
        if verbs.is_empty() {
            return false;
        }
        app.ensure_verb_icons(&verbs);
        items.push(MenuEntry::Sep);
        let p = target.path().clone();
        let mut has_term = false;
        for v in &verbs {
            if v.label.to_ascii_lowercase().contains("terminal") {
                has_term = true;
            }
            items.push(MenuEntry::Row(MenuRow::verb(v, p.clone())));
        }
        has_term
    };

    let term_verbs = app
        .shell_verbs
        .verbs_for_target(&crate::fs::shell_verbs::ShellVerbTarget::Background(app.active_pane().dir.clone()));
    app.ensure_verb_icons(&term_verbs);
    let term_key: Option<String> = term_verbs
        .iter()
        .find(|v| v.label.to_ascii_lowercase().contains("terminal"))
        .map(|v| v.icon_key.clone());
    let term_row = |label: &'static str, right: &'static str, action: HitAction| -> MenuRow {
        if let Some(ref k) = term_key {
            MenuRow::bmp(k.clone(), Some(theme::icons::TERMINAL), None, label, right, action)
        } else {
            MenuRow::simple(Some(theme::icons::TERMINAL), None, label, right, action)
        }
    };
    let folder_key: &'static str = if app.icon_cache.contains_key("__folder_jumbo__") {
        "__folder_jumbo__"
    } else {
        "__folder_sm__"
    };

    let mut items: Vec<MenuEntry> = Vec::new();
    let mut flyout: Option<(usize, Vec<MenuEntry>)> = None;
    let (mut mx, mut my, menu_w, is_context_menu) = match &menu {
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
            let (has_sel, has_zip, is_recycle, is_net) = {
                let pane = app.active_pane();
                let has_zip = pane
                    .primary_selected
                    .as_ref()
                    .and_then(|p| p.extension())
                    .and_then(|e| e.to_str())
                    .map(|e| matches!(e.to_ascii_lowercase().as_str(), "zip" | "tar" | "gz" | "7z"))
                    .unwrap_or(false);
                (!pane.selected.is_empty(), has_zip, pane.is_recycle_view, pane.is_network_view)
            };
            let fit = SubToolbarFit::compute(app.layout.subtoolbar.w, is_recycle, is_net);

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
                if !fit.show_paste && crate::platform::has_clipboard_files() {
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
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::ARCHIVE), None, "Extract", "", HitAction::ToolbarExtract)));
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
                    sel.is_dir().then(|| sel.clone())
                } else {
                    pane.dir.is_dir().then(|| pane.dir.clone())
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
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::CLEAR_SELECTION), None, "Select none", "Esc", HitAction::MenuClearSelection)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::SYNC), None, "Invert selection", "", HitAction::MenuInvertSelection)));
            items.push(MenuEntry::Sep);
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::RENAME), None, "Batch Rename...", "", HitAction::MenuBatchRename)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GIT_BRANCH), None, "Clone Git Repo...", "", HitAction::MenuGitCloneModal)));
            items.push(MenuEntry::Row(term_row("Open Terminal Here", "Ctrl+`", HitAction::MenuOpenTerminal)));
            items.push(MenuEntry::Sep);
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
            (anchor.x + anchor.w - 228.0, anchor.y + anchor.h + 5.0, 228.0, false)
        }
        ActiveMenu::GitBranch { .. } => unreachable!(),
        ActiveMenu::Context { x, y, pane_id, show_more, show_new_sub } => {
            let (has_sel, is_recycle, primary_sel, sel_paths, pane_dir, is_ftp, is_search) = {
                let pane = &app.panes[*pane_id];
                let sel_paths: Vec<PathBuf> = pane.selected.iter().cloned().collect();
                (
                    !pane.selected.is_empty(),
                    pane.is_recycle_view,
                    pane.primary_selected.clone(),
                    sel_paths,
                    pane.dir.clone(),
                    pane.ftp.is_some(),
                    pane.is_search_mode,
                )
            };
            let has_zip = primary_sel
                .as_ref()
                .and_then(|p| p.extension())
                .and_then(|e| e.to_str())
                .map(|e| matches!(e.to_ascii_lowercase().as_str(), "zip" | "tar" | "gz" | "7z"))
                .unwrap_or(false);
            if is_recycle {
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
                    if p.is_dir() && !is_ftp {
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
                    }
                    if !is_ftp && (is_search || ext == "lnk") {
                        items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::FOLDER_OPEN), None, "Open file location", "", HitAction::CtxOpenFileLocation(p.clone()))));
                    }
                    if !is_ftp {
                        if has_zip {
                            items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Smart Extract", "", HitAction::CtxExtract)));
                        } else if !sel_paths.is_empty() {
                            items.push(MenuEntry::Row(MenuRow::bmp("ext_lg:zip", Some(theme::icons::ARCHIVE), None, "Compress to ZIP", "", HitAction::CtxCompressZip(sel_paths.clone()))));
                        }
                    }
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Copy as path", "Ctrl+Shift+C", HitAction::CtxCopyPath)));
                if !is_ftp {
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
                if app.show_tags && !is_ftp {
                    items.push(MenuEntry::Sep);
                    let active_tag = primary_sel.as_ref().and_then(|p| app.fs.tags.get(p));
                    items.push(MenuEntry::TagStrip(active_tag));
                }
                if !is_ftp {
                    if let Some(ref p) = primary_sel {
                        let target = if p.is_dir() {
                            crate::fs::shell_verbs::ShellVerbTarget::Directory(p.clone())
                        } else {
                            crate::fs::shell_verbs::ShellVerbTarget::File(p.clone())
                        };
                        let has_term = push_verbs(app, &mut items, target);
                        if !has_term {
                            items.push(MenuEntry::Row(term_row("Open in Terminal", "", HitAction::CtxOpenTerminal)));
                        }
                    }
                    items.push(MenuEntry::Sep);
                    if *show_more {
                        let target = primary_sel.clone().unwrap_or_else(|| pane_dir.clone());
                        let mut more_items = Vec::new();
                        if target.is_dir() {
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
                if crate::platform::has_clipboard_files() {
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PASTE), None, "Paste", "Ctrl+V", HitAction::CtxPaste)));
                    items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::LINK), None, "Paste shortcut", "", HitAction::CtxPasteShortcut)));
                }
                items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Refresh", "F5", HitAction::NavRefresh)));
                if !is_ftp {
                    let has_term = push_verbs(app, &mut items, crate::fs::shell_verbs::ShellVerbTarget::Background(pane_dir.clone()));
                    if !has_term {
                        items.push(MenuEntry::Sep);
                        items.push(MenuEntry::Row(term_row("Open Terminal Here", "Ctrl+`", HitAction::CtxOpenTerminal)));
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
                        if target.is_dir() {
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
                if p.is_dir() {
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
                } else if p.is_dir() {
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
                    if !*is_drive && p.is_dir() {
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
                items.push(MenuEntry::Row(term_row("Open Terminal Here", "Ctrl+`", HitAction::CtxOpenTerminal)));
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
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::REFRESH), None, "Refresh", "F5", HitAction::NavRefresh)));
            items.push(MenuEntry::Row(term_row("Open Terminal Here", "Ctrl+`", HitAction::CtxOpenTerminal)));
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::PLUS), None, "New Tab", "Ctrl+T", HitAction::TabNew)));
            items.push(MenuEntry::Sep);
            items.push(MenuEntry::Row(MenuRow::simple(Some(theme::icons::GEAR), None, "Settings...", "Ctrl+,", HitAction::OpenSettingsModal)));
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
    if is_context_menu {
        (mx, my) = compute_context_menu_origin(mx, my, menu_w, total_h, win.w, win.h, 8.0);
    } else {
        mx = mx.clamp(8.0, (win.w - menu_w - 8.0).max(8.0));
        my = my.clamp(8.0, (win.h - total_h - 8.0).max(8.0));
    }

    let menu_r = Rect::new(mx, my, menu_w, total_h);
    push_hit(app, win, HitAction::MenuDismiss, CursorKind::Arrow, None);
    gfx.fill_rounded_rect(menu_r, 10.0, pal.bg_menu);
    gfx.stroke_rounded_rect(menu_r, 10.0, pal.border_menu, 1.0);
    push_hit(app, menu_r, HitAction::Noop, CursorKind::Arrow, None);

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
                    if hov {
                        gfx.fill_rounded_rect(br, 6.0, if b.danger { theme::ACCENT_RED_BG } else { pal.bg_hover });
                    }
                    let icol = if hov && b.danger {
                        theme::ACCENT_RED
                    } else if hov {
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
                let hov = menu_hovered(app, rr) || is_flyout_parent;
                if hov {
                    gfx.fill_rounded_rect(
                        rr,
                        6.0,
                        if row.danger { theme::ACCENT_RED_BG } else { pal.bg_hover },
                    );
                }

                let mut tx = rr.x + 9.0;
                if has_any_dot {
                    if row.dot == Some(true) {
                        gfx.draw_text(theme::icons::CHECK, Rect::new(tx - 1.0, rr.y, 12.0, rr.h), FontKey::Icon10, pal.text_primary, TextAlign::Center);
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
                            if let Some(bmp) = row.icon_bmp.as_deref().and_then(|k| app.icon_cache.get(k)) {
                                let dst = Rect::new(icon_box.x, icon_box.y + (icon_box.h - 16.0) * 0.5, 16.0, 16.0);
                                draw_bitmap_fit(gfx, bmp, dst, 1.0);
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

    if let Some((_, sub_items)) = flyout {
        let has_shortcuts = sub_items.iter().any(|e| matches!(e, MenuEntry::Row(r) if !r.right.is_empty()));
        let sub_w: f32 = if has_shortcuts { 248.0 } else { 228.0 };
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
            menu_r.x + menu_r.w - 2.0
        } else {
            (menu_r.x - sub_w + 2.0).max(8.0)
        };
        let sy = (flyout_row_y - pad_v).clamp(8.0, (win.h - sub_h - 8.0).max(8.0));
        let sub_r = Rect::new(sx, sy, sub_w, sub_h);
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
                    if hov {
                        gfx.fill_rounded_rect(rr, 6.0, if row.danger { theme::ACCENT_RED_BG } else { pal.bg_hover });
                    }
                    let icon_box = Rect::new(rr.x + 9.0, rr.y, 16.0, rr.h);
                    let icol = row.icon_color.unwrap_or(if hov { pal.text_primary } else { pal.text_secondary });
                    if let Some(bmp) = row.icon_bmp.as_deref().and_then(|k| app.icon_cache.get(k)) {
                        let dst = Rect::new(icon_box.x, icon_box.y + (icon_box.h - 16.0) * 0.5, 16.0, 16.0);
                        draw_bitmap_fit(gfx, bmp, dst, 1.0);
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
            foot_btns.push((theme::icons::CHECK, "Commit", HitAction::StatusGitCommitModal));
        }
    }

    let foot_btn_widths: Vec<f32> = foot_btns
        .iter()
        .map(|(_, lbl, _)| gfx.measure_text(lbl, FontKey::Ui115) + 26.0)
        .collect();
    let foot_req_w = foot_btn_widths.iter().sum::<f32>()
        + (foot_btn_widths.len().saturating_sub(1) as f32) * 4.0
        + 18.0;

    let visible_rows = branches.len().clamp(1, 9);
    let menu_w = foot_req_w.max(308.0).min((win.w - 16.0).max(240.0));
    let header_h = 36.0;
    let row_h = 30.0;
    let summary_h = if status_summary.is_empty() { 0.0 } else { 24.0 };
    let footer_h = 38.0;
    let total_h = header_h + 6.0 + visible_rows as f32 * row_h + 6.0 + summary_h + footer_h;

    let mx = (anchor.x + anchor.w - menu_w).clamp(8.0, (win.w - menu_w - 8.0).max(8.0));
    let my = (anchor.y - total_h - 6.0).clamp(8.0, (win.h - total_h - 8.0).max(8.0));
    let menu_r = Rect::new(mx, my, menu_w, total_h);

    push_hit(app, win, HitAction::MenuDismiss, CursorKind::Arrow, None);
    gfx.fill_rounded_rect(
        Rect::new(menu_r.x, menu_r.y + 3.0, menu_r.w, menu_r.h),
        10.0,
        pal.shadow.with_alpha(if pal.is_dark { 0.35 } else { 0.14 }),
    );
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
    if create_hov {
        gfx.fill_rounded_rect(create_r, 5.0, pal.bg_hover);
    }
    let create_col = if create_hov { pal.text_primary } else { pal.text_secondary };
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
        for b in branches.into_iter().take(9) {
            let rr = Rect::new(menu_r.x + 6.0, cy + 1.0, menu_r.w - 12.0, row_h - 2.0);
            let show_del = !b.is_head && !b.is_remote;
            let del_r = Rect::new(rr.x + rr.w - 26.0, rr.y + 3.0, 22.0, rr.h - 6.0);
            let del_hov = show_del && menu_hovered(app, del_r);
            let row_hov = !del_hov && menu_hovered(app, rr);

            if b.is_head || row_hov {
                gfx.fill_rounded_rect(rr, 5.0, pal.bg_hover);
            }

            let icon_col = if b.is_head || row_hov { pal.text_primary } else { pal.text_muted };
            draw_git_branch_icon(
                gfx,
                Rect::new(rr.x + 9.0, rr.y + (rr.h - 12.0) * 0.5, 12.0, 12.0),
                icon_col,
            );

            let right_reserve = if b.is_head || show_del { 32.0 } else { 12.0 };
            let text_w = (rr.w - 28.0 - right_reserve).max(30.0);
            gfx.draw_text(
                &b.name,
                Rect::new(rr.x + 27.0, rr.y, text_w, rr.h),
                FontKey::Ui12,
                if b.is_head || row_hov { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            push_hit(app, rr, HitAction::MenuSwitchBranch(b.name.clone()), CursorKind::Pointer, None);

            if b.is_head {
                let cx = rr.x + rr.w - 15.0;
                let cy = rr.y + rr.h * 0.5;
                gfx.stroke_polyline(
                    &[(cx - 4.0, cy + 0.2), (cx - 1.3, cy + 3.0), (cx + 4.2, cy - 2.8)],
                    pal.text_secondary,
                    1.1,
                );
            } else if show_del && (row_hov || del_hov) {
                if del_hov {
                    gfx.fill_rounded_rect(del_r, 4.0, theme::ACCENT_RED_BG);
                }
                gfx.draw_text(
                    theme::icons::TRASH,
                    del_r,
                    FontKey::Icon10,
                    if del_hov { theme::ACCENT_RED } else { pal.text_dim },
                    TextAlign::Center,
                );
                push_hit(app, del_r, HitAction::MenuDeleteBranch(b.name.clone()), CursorKind::Pointer, Some("Delete branch"));
            }

            cy += row_h;
        }
    }

    if !status_summary.is_empty() {
        let sum_y = menu_r.y + menu_r.h - footer_h - summary_h;
        gfx.draw_line(menu_r.x + 1.0, sum_y, menu_r.x + menu_r.w - 1.0, sum_y, pal.border_subtle, 1.0);
        gfx.draw_text(
            &status_summary,
            Rect::new(menu_r.x + 12.0, sum_y, menu_r.w - 24.0, summary_h),
            FontKey::Ui11,
            pal.text_muted,
            TextAlign::Left,
        );
    }

    let foot_y = menu_r.y + menu_r.h - footer_h;
    gfx.draw_line(menu_r.x + 1.0, foot_y, menu_r.x + menu_r.w - 1.0, foot_y, pal.border_subtle, 1.0);

    let mut fx = menu_r.x + 9.0;
    for ((icon, label, act), w) in foot_btns.into_iter().zip(foot_btn_widths.into_iter()) {
        if fx + w > menu_r.x + menu_r.w - 6.0 {
            break;
        }
        let r = Rect::new(fx, foot_y + 6.0, w, footer_h - 12.0);
        let hov = menu_hovered(app, r);
        if hov {
            gfx.fill_rounded_rect(r, 5.0, pal.bg_hover);
        }
        let col = if hov { pal.text_primary } else { pal.text_secondary };
        gfx.draw_text(icon, Rect::new(r.x + 6.0, r.y, 12.0, r.h), FontKey::Icon10, col, TextAlign::Center);
        gfx.draw_text(label, Rect::new(r.x + 20.0, r.y, r.w - 24.0, r.h), FontKey::Ui115, col, TextAlign::Left);
        push_hit(app, r, act, CursorKind::Pointer, None);
        fx += w + 4.0;
    }
}

fn draw_active_modal(app: &mut VelumApp, gfx: &Renderer, win: Rect, pal: &Palette) {
    let Some(mut modal) = app.active_modal.take() else {
        return;
    };

    gfx.fill_rect(win, pal.bg_modal_backdrop);
    push_hit(app, win, HitAction::ModalClose, CursorKind::Arrow, None);

    match &mut modal {
        ActiveModal::CommandPalette { input, selected_idx, scroll_offset } => {
            let mw = 600.0f32.min(win.w - 32.0);
            let filtered = filter_palette(&input.text);
            let total = filtered.len();
            let list_rows = total.min(9);
            let mh = 56.0 + (list_rows as f32 * 36.0) + if total == 0 { 42.0 } else { 12.0 };
            let mr = Rect::new((win.w - mw) * 0.5, (win.h * 0.14).max(42.0), mw, mh);

            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);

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
                for (offset_i, &cmd_idx) in filtered.iter().skip(start).take(9).enumerate() {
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
                if total > 9 {
                    let track_h = 9.0 * 36.0;
                    let thumb_h = ((9.0 / total as f32) * track_h).max(24.0);
                    let progress = start as f32 / (total - 9).max(1) as f32;
                    let ty = mr.y + 58.0 + progress * (track_h - thumb_h);
                    gfx.fill_rounded_rect(Rect::new(mr.x + mr.w - 10.0, ty, 4.0, thumb_h), 2.0, pal.scrollbar_thumb);
                }
            }
        }
        ActiveModal::GitCommit { repo_root: _, input, stage_all, staged_count, unstaged_count } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let show_stage_toggle = *unstaged_count > 0;
            let mh = if show_stage_toggle { 196.0 } else { 166.0 };
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(
                Rect::new(mr.x, mr.y + 4.0, mr.w, mr.h),
                12.0,
                pal.shadow.with_alpha(if pal.is_dark { 0.42 } else { 0.16 }),
            );
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);

            gfx.draw_text("Commit Changes", Rect::new(mr.x + 18.0, mr.y + 14.0, mr.w - 58.0, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            let close_r = Rect::new(mr.x + mr.w - 36.0, mr.y + 12.0, 24.0, 24.0);
            if modal_hovered(app, close_r) {
                gfx.fill_rounded_rect(close_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(theme::icons::CLOSE, close_r, FontKey::Icon10, pal.text_muted, TextAlign::Center);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);

            let sub = if *staged_count > 0 && *unstaged_count > 0 {
                format!("{staged_count} staged · {unstaged_count} unstaged")
            } else if *staged_count > 0 {
                format!("{staged_count} staged file(s) ready")
            } else {
                format!("{unstaged_count} changed file(s)")
            };
            gfx.draw_text(&sub, Rect::new(mr.x + 18.0, mr.y + 38.0, mr.w - 36.0, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);

            let box_r = Rect::new(mr.x + 18.0, mr.y + 64.0, mr.w - 36.0, 34.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            input.draw(gfx, box_r.inset(10.0, 0.0), FontKey::Ui125, pal);

            if show_stage_toggle {
                let tg_r = Rect::new(mr.x + 18.0, mr.y + 108.0, mr.w - 36.0, 24.0);
                let tg_hov = modal_hovered(app, tg_r);
                let cb_r = Rect::new(tg_r.x, tg_r.y + 4.0, 16.0, 16.0);
                let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
                if *stage_all {
                    gfx.fill_rounded_rect(cb_r, 4.0, accent);
                    gfx.draw_text(theme::icons::CHECK, cb_r, FontKey::Icon10, contrast_fg(accent), TextAlign::Center);
                } else {
                    gfx.fill_rounded_rect(cb_r, 4.0, pal.bg_input);
                    gfx.stroke_rounded_rect(cb_r, 4.0, if tg_hov { pal.border_focus } else { pal.border_subtle }, 1.0);
                }
                gfx.draw_text(
                    "Stage all modified & untracked changes",
                    Rect::new(tg_r.x + 24.0, tg_r.y, tg_r.w - 24.0, tg_r.h),
                    FontKey::Ui12,
                    if tg_hov { pal.text_primary } else { pal.text_secondary },
                    TextAlign::Left,
                );
                push_hit(app, tg_r, HitAction::GitCommitToggleStageAll, CursorKind::Pointer, None);
            }

            let can_submit = !input.text.trim().is_empty() && (*staged_count > 0 || (*stage_all && *unstaged_count > 0));
            let cancel_r = Rect::new(mr.x + mr.w - 180.0, mr.y + mh - 46.0, 74.0, 30.0);
            let ok_r = Rect::new(mr.x + mr.w - 98.0, mr.y + mh - 46.0, 80.0, 30.0);
            let c_hov = modal_hovered(app, cancel_r);
            let o_hov = can_submit && modal_hovered(app, ok_r);
            gfx.fill_rounded_rect(cancel_r, 6.0, if c_hov { pal.bg_hover } else { pal.bg_input });
            gfx.draw_text("Cancel", cancel_r, FontKey::Ui12, if c_hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);

            let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
            if can_submit {
                gfx.fill_rounded_rect(ok_r, 6.0, if o_hov { accent } else { accent.with_alpha(0.90) });
                gfx.draw_text("Commit", ok_r, FontKey::Ui125Semi, contrast_fg(accent), TextAlign::Center);
            } else {
                gfx.fill_rounded_rect(ok_r, 6.0, pal.bg_input);
                gfx.draw_text("Commit", ok_r, FontKey::Ui125, pal.text_dim, TextAlign::Center);
            }
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::GitCommitSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::GitClone { url_input, .. } => {
            let mw = 460.0f32.min(win.w - 32.0);
            let mh = 166.0;
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(
                Rect::new(mr.x, mr.y + 4.0, mr.w, mr.h),
                12.0,
                pal.shadow.with_alpha(if pal.is_dark { 0.42 } else { 0.16 }),
            );
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.draw_text("Clone Git Repository", Rect::new(mr.x + 18.0, mr.y + 14.0, mr.w - 58.0, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            let close_r = Rect::new(mr.x + mr.w - 36.0, mr.y + 12.0, 24.0, 24.0);
            if modal_hovered(app, close_r) {
                gfx.fill_rounded_rect(close_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(theme::icons::CLOSE, close_r, FontKey::Icon10, pal.text_muted, TextAlign::Center);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);

            gfx.draw_text("Enter HTTPS or SSH repository URL", Rect::new(mr.x + 18.0, mr.y + 38.0, mr.w - 36.0, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
            let box_r = Rect::new(mr.x + 18.0, mr.y + 64.0, mr.w - 36.0, 34.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            url_input.draw(gfx, box_r.inset(10.0, 0.0), FontKey::Mono12, pal);

            let can_submit = !url_input.text.trim().is_empty();
            let cancel_r = Rect::new(mr.x + mr.w - 180.0, mr.y + mh - 46.0, 74.0, 30.0);
            let ok_r = Rect::new(mr.x + mr.w - 98.0, mr.y + mh - 46.0, 80.0, 30.0);
            let c_hov = modal_hovered(app, cancel_r);
            let o_hov = can_submit && modal_hovered(app, ok_r);
            gfx.fill_rounded_rect(cancel_r, 6.0, if c_hov { pal.bg_hover } else { pal.bg_input });
            gfx.draw_text("Cancel", cancel_r, FontKey::Ui12, if c_hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);

            let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
            if can_submit {
                gfx.fill_rounded_rect(ok_r, 6.0, if o_hov { accent } else { accent.with_alpha(0.90) });
                gfx.draw_text("Clone", ok_r, FontKey::Ui125Semi, contrast_fg(accent), TextAlign::Center);
            } else {
                gfx.fill_rounded_rect(ok_r, 6.0, pal.bg_input);
                gfx.draw_text("Clone", ok_r, FontKey::Ui125, pal.text_dim, TextAlign::Center);
            }
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::GitCloneSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::NetworkConnect { unc_input, drive_letters, drive_idx } => {
            let mw = 460.0f32.min(win.w - 32.0);
            let mh = 202.0;
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.draw_text("Connect Network Share / Map Drive", Rect::new(mr.x + 18.0, mr.y + 14.0, mr.w - 36.0, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            let box_r = Rect::new(mr.x + 18.0, mr.y + 46.0, mr.w - 36.0, 32.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            unc_input.draw(gfx, box_r.inset(8.0, 0.0), FontKey::Mono12, pal);

            gfx.draw_text("Drive letter", Rect::new(mr.x + 18.0, mr.y + 92.0, 90.0, 28.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            let drv_r = Rect::new(mr.x + 112.0, mr.y + 92.0, mr.w - 130.0, 28.0);
            let drv_hov = modal_hovered(app, drv_r);
            gfx.fill_rounded_rect(drv_r, 6.0, if drv_hov { pal.bg_hover } else { pal.bg_input });
            gfx.stroke_rounded_rect(drv_r, 6.0, pal.border_subtle, 1.0);
            let drv_lbl = drive_letters.get(*drive_idx).map(|s| s.as_str()).unwrap_or("None (UNC path only)");
            gfx.draw_text(drv_lbl, Rect::new(drv_r.x + 10.0, drv_r.y, drv_r.w - 30.0, drv_r.h), FontKey::Ui12, pal.text_primary, TextAlign::Left);
            gfx.draw_text(theme::icons::CHEVRON_DOWN, Rect::new(drv_r.x + drv_r.w - 22.0, drv_r.y, 16.0, drv_r.h), FontKey::Icon10, pal.text_muted, TextAlign::Center);
            push_hit(app, drv_r, HitAction::NetworkConnectDriveCycle, CursorKind::Pointer, Some("Click to cycle available drive letter"));

            let cancel_r = Rect::new(mr.x + mr.w - 178.0, mr.y + mh - 44.0, 74.0, 28.0);
            let ok_r = Rect::new(mr.x + mr.w - 96.0, mr.y + mh - 44.0, 78.0, 28.0);
            gfx.fill_rounded_rect(cancel_r, 6.0, pal.bg_input);
            gfx.draw_text("Cancel", cancel_r, FontKey::Ui12, pal.text_secondary, TextAlign::Center);
            gfx.fill_rounded_rect(ok_r, 6.0, pal.bg_selected);
            gfx.draw_text("Connect", ok_r, FontKey::Ui125Semi, pal.text_primary, TextAlign::Center);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::NetworkConnectSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::FtpConnect { url_input } => {
            let mw = 460.0f32.min(win.w - 32.0);
            let mh = 172.0;
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.draw_text("Connect to FTP / FTPS Server", Rect::new(mr.x + 18.0, mr.y + 14.0, mr.w - 36.0, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            gfx.draw_text("Supports ftp://<host>:21 and ftps://<host>:990 (SFTP not supported)", Rect::new(mr.x + 18.0, mr.y + 38.0, mr.w - 36.0, 18.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
            let box_r = Rect::new(mr.x + 18.0, mr.y + 66.0, mr.w - 36.0, 32.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            url_input.draw(gfx, box_r.inset(8.0, 0.0), FontKey::Mono12, pal);

            let cancel_r = Rect::new(mr.x + mr.w - 178.0, mr.y + mh - 44.0, 74.0, 28.0);
            let ok_r = Rect::new(mr.x + mr.w - 96.0, mr.y + mh - 44.0, 78.0, 28.0);
            gfx.fill_rounded_rect(cancel_r, 6.0, pal.bg_input);
            gfx.draw_text("Cancel", cancel_r, FontKey::Ui12, pal.text_secondary, TextAlign::Center);
            gfx.fill_rounded_rect(ok_r, 6.0, pal.bg_selected);
            gfx.draw_text("Connect", ok_r, FontKey::Ui125Semi, pal.text_primary, TextAlign::Center);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::FtpConnectSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::FtpAuth { loc, user_input, pass_input, active_field, error, .. } => {
            let mw = 440.0f32.min(win.w - 32.0);
            let mh = if error.is_some() { 236.0 } else { 214.0 };
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.draw_text("FTP Authentication", Rect::new(mr.x + 18.0, mr.y + 14.0, mr.w - 36.0, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            gfx.draw_text(&loc.display_url(), Rect::new(mr.x + 18.0, mr.y + 38.0, mr.w - 36.0, 18.0), FontKey::Mono11, pal.text_muted, TextAlign::Left);

            let mut fy = mr.y + 66.0;
            if let Some(err) = error {
                gfx.draw_text(err, Rect::new(mr.x + 18.0, fy, mr.w - 36.0, 18.0), FontKey::Ui115, theme::ACCENT_AMBER, TextAlign::Left);
                fy += 22.0;
            }

            gfx.draw_text("Username", Rect::new(mr.x + 18.0, fy, 74.0, 30.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            let ubox = Rect::new(mr.x + 98.0, fy, mr.w - 116.0, 30.0);
            gfx.fill_rounded_rect(ubox, 6.0, if *active_field == 0 { pal.bg_input_focus } else { pal.bg_input });
            gfx.stroke_rounded_rect(ubox, 6.0, if *active_field == 0 { pal.border_focus } else { pal.border_subtle }, 1.0);
            user_input.draw(gfx, ubox.inset(8.0, 0.0), FontKey::Mono12, pal);
            push_hit(app, ubox, HitAction::FtpAuthField(0), CursorKind::Text, None);
            fy += 38.0;

            gfx.draw_text("Password", Rect::new(mr.x + 18.0, fy, 74.0, 30.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
            let pbox = Rect::new(mr.x + 98.0, fy, mr.w - 116.0, 30.0);
            gfx.fill_rounded_rect(pbox, 6.0, if *active_field == 1 { pal.bg_input_focus } else { pal.bg_input });
            gfx.stroke_rounded_rect(pbox, 6.0, if *active_field == 1 { pal.border_focus } else { pal.border_subtle }, 1.0);
            let masked = if pass_input.text.is_empty() {
                "Password".to_string()
            } else {
                "•".repeat(pass_input.text.chars().count())
            };
            gfx.draw_text(
                &masked,
                pbox.inset(8.0, 0.0),
                FontKey::Mono12,
                if pass_input.text.is_empty() { pal.text_dim } else { pal.text_primary },
                TextAlign::Left,
            );
            push_hit(app, pbox, HitAction::FtpAuthField(1), CursorKind::Text, None);

            let cancel_r = Rect::new(mr.x + mr.w - 178.0, mr.y + mh - 44.0, 74.0, 28.0);
            let ok_r = Rect::new(mr.x + mr.w - 96.0, mr.y + mh - 44.0, 78.0, 28.0);
            gfx.fill_rounded_rect(cancel_r, 6.0, pal.bg_input);
            gfx.draw_text("Cancel", cancel_r, FontKey::Ui12, pal.text_secondary, TextAlign::Center);
            gfx.fill_rounded_rect(ok_r, 6.0, pal.bg_selected);
            gfx.draw_text("Sign in", ok_r, FontKey::Ui125Semi, pal.text_primary, TextAlign::Center);
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, HitAction::FtpAuthSubmit, CursorKind::Pointer, None);
        }
        ActiveModal::GitCreateBranch { input, .. } => {
            let mw = 420.0f32.min(win.w - 32.0);
            let mh = 166.0;
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(
                Rect::new(mr.x, mr.y + 4.0, mr.w, mr.h),
                12.0,
                pal.shadow.with_alpha(if pal.is_dark { 0.42 } else { 0.16 }),
            );
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);
            gfx.draw_text("Create Git Branch", Rect::new(mr.x + 18.0, mr.y + 14.0, mr.w - 58.0, 22.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            let close_r = Rect::new(mr.x + mr.w - 36.0, mr.y + 12.0, 24.0, 24.0);
            if modal_hovered(app, close_r) {
                gfx.fill_rounded_rect(close_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(theme::icons::CLOSE, close_r, FontKey::Icon10, pal.text_muted, TextAlign::Center);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);

            gfx.draw_text("Creates and switches to the new local branch", Rect::new(mr.x + 18.0, mr.y + 38.0, mr.w - 36.0, 16.0), FontKey::Ui115, pal.text_muted, TextAlign::Left);
            let box_r = Rect::new(mr.x + 18.0, mr.y + 64.0, mr.w - 36.0, 34.0);
            gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(box_r, 6.0, pal.border_focus, 1.0);
            input.draw(gfx, box_r.inset(10.0, 0.0), FontKey::Mono12, pal);

            let can_submit = !input.text.trim().is_empty();
            let cancel_r = Rect::new(mr.x + mr.w - 196.0, mr.y + mh - 46.0, 74.0, 30.0);
            let ok_r = Rect::new(mr.x + mr.w - 114.0, mr.y + mh - 46.0, 96.0, 30.0);
            let c_hov = modal_hovered(app, cancel_r);
            let o_hov = can_submit && modal_hovered(app, ok_r);
            gfx.fill_rounded_rect(cancel_r, 6.0, if c_hov { pal.bg_hover } else { pal.bg_input });
            gfx.draw_text("Cancel", cancel_r, FontKey::Ui12, if c_hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);

            let accent = app.settings.selection_accent.swatch_color(pal.is_dark);
            if can_submit {
                gfx.fill_rounded_rect(ok_r, 6.0, if o_hov { accent } else { accent.with_alpha(0.90) });
                gfx.draw_text("Create", ok_r, FontKey::Ui125Semi, contrast_fg(accent), TextAlign::Center);
            } else {
                gfx.fill_rounded_rect(ok_r, 6.0, pal.bg_input);
                gfx.draw_text("Create", ok_r, FontKey::Ui125, pal.text_dim, TextAlign::Center);
            }
            push_hit(app, cancel_r, HitAction::ModalClose, CursorKind::Pointer, None);
            push_hit(app, ok_r, if can_submit { HitAction::GitCreateBranchSubmit } else { HitAction::Noop }, if can_submit { CursorKind::Pointer } else { CursorKind::Arrow }, None);
        }
        ActiveModal::Settings { custom_hex_input } => {
            use crate::theme::{IconSizePreset, IconStyle, RowDensity, SelectionAccent};
            let mw = 656.0f32.min(win.w - 32.0);
            let mh = 492.0f32.min(win.h - 32.0);
            let mr = Rect::new((win.w - mw) * 0.5, (win.h - mh) * 0.5, mw, mh);
            gfx.fill_rounded_rect(mr, 12.0, pal.bg_menu);
            gfx.stroke_rounded_rect(mr, 12.0, pal.border_menu, 1.0);
            push_hit(app, mr, HitAction::Noop, CursorKind::Arrow, None);

            gfx.draw_text("Settings", Rect::new(mr.x + 20.0, mr.y + 14.0, 220.0, 24.0), FontKey::Ui14Semi, pal.text_primary, TextAlign::Left);
            let close_r = Rect::new(mr.x + mr.w - 38.0, mr.y + 12.0, 26.0, 26.0);
            if modal_hovered(app, close_r) {
                gfx.fill_rounded_rect(close_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(theme::icons::CLOSE, close_r, FontKey::Icon10, pal.text_muted, TextAlign::Center);
            push_hit(app, close_r, HitAction::ModalClose, CursorKind::Pointer, None);
            gfx.draw_line(mr.x + 16.0, mr.y + 44.0, mr.x + mr.w - 16.0, mr.y + 44.0, pal.border_subtle, 1.0);

            let col_gap = 24.0;
            let left_w = ((mw - 40.0 - col_gap) * 0.51).max(240.0);
            let right_w = (mw - 40.0 - col_gap - left_w).max(220.0);
            let lx = mr.x + 20.0;
            let rx_col = lx + left_w + col_gap;
            gfx.draw_line(rx_col - col_gap * 0.5, mr.y + 56.0, rx_col - col_gap * 0.5, mr.y + mh - 54.0, pal.border_subtle, 1.0);

            gfx.draw_text("Selection Highlight", Rect::new(lx, mr.y + 56.0, left_w, 18.0), FontKey::Ui125Semi, pal.text_primary, TextAlign::Left);

            let mut sx = lx;
            let sy = mr.y + 82.0;
            for (label, accent) in SelectionAccent::PRESETS {
                let sw_r = Rect::new(sx, sy, 26.0, 26.0);
                let active = app.settings.selection_accent == accent;
                let hov = modal_hovered(app, sw_r);
                let col = accent.swatch_color(pal.is_dark);
                gfx.fill_rounded_rect(sw_r, 13.0, col);
                if active {
                    gfx.stroke_rounded_rect(sw_r.inset(-2.5, -2.5), 15.5, pal.text_primary, 1.8);
                } else if hov {
                    gfx.stroke_rounded_rect(sw_r.inset(-1.5, -1.5), 14.5, pal.border_focus, 1.0);
                } else {
                    gfx.stroke_rounded_rect(sw_r, 13.0, pal.border_subtle, 1.0);
                }
                push_hit(app, sw_r, HitAction::SettingsSelectAccent(accent), CursorKind::Pointer, Some(label));
                sx += 36.0;
            }

            let hex_box = Rect::new(lx, mr.y + 118.0, 92.0, 28.0);
            gfx.fill_rounded_rect(hex_box, 6.0, pal.bg_input_focus);
            gfx.stroke_rounded_rect(hex_box, 6.0, pal.border_focus, 1.0);
            custom_hex_input.draw(gfx, hex_box.inset(8.0, 0.0), FontKey::Mono115, pal);

            let apply_r = Rect::new(lx + 98.0, mr.y + 118.0, 56.0, 28.0);
            let apply_hov = modal_hovered(app, apply_r);
            gfx.fill_rounded_rect(apply_r, 6.0, if apply_hov { pal.bg_selected } else { pal.bg_input });
            gfx.stroke_rounded_rect(apply_r, 6.0, pal.border_subtle, 1.0);
            gfx.draw_text("Apply", apply_r, FontKey::Ui12, pal.text_primary, TextAlign::Center);
            push_hit(app, apply_r, HitAction::SettingsApplyCustomHex, CursorKind::Pointer, None);

            let prev_r = Rect::new(lx + 162.0, mr.y + 118.0, left_w - 162.0, 28.0);
            gfx.fill_rounded_rect(prev_r, 6.0, pal.bg_selected);
            gfx.stroke_rounded_rect(prev_r, 6.0, pal.border_selected, 1.0);
            gfx.draw_text("Selected preview", prev_r.inset(8.0, 0.0), FontKey::Ui115, pal.text_primary, TextAlign::Center);

            gfx.draw_line(lx, mr.y + 160.0, lx + left_w, mr.y + 160.0, pal.border_subtle, 1.0);

            gfx.draw_text("Icons & Layout", Rect::new(lx, mr.y + 172.0, left_w, 18.0), FontKey::Ui125Semi, pal.text_primary, TextAlign::Left);

            let mut iy = mr.y + 200.0;
            let seg_row = |app: &mut VelumApp, label: &str, y: f32, opts: &[(&str, bool, HitAction)]| {
                gfx.draw_text(label, Rect::new(lx, y, 88.0, 28.0), FontKey::Ui12, pal.text_secondary, TextAlign::Left);
                let ctrl_x = lx + 92.0;
                let ctrl_w = (left_w - 92.0).max(120.0);
                let bg = Rect::new(ctrl_x, y, ctrl_w, 28.0);
                gfx.fill_rounded_rect(bg, 7.0, pal.bg_input);
                gfx.stroke_rounded_rect(bg, 7.0, pal.border_subtle, 1.0);
                let seg_w = ctrl_w / opts.len() as f32;
                for (i, (olbl, active, act)) in opts.iter().enumerate() {
                    let sr = Rect::new(ctrl_x + i as f32 * seg_w + 2.0, y + 2.0, seg_w - 4.0, 24.0);
                    let hov = modal_hovered(app, sr);
                    if *active {
                        gfx.fill_rounded_rect(sr, 5.0, pal.bg_selected);
                        gfx.stroke_rounded_rect(sr, 5.0, pal.border_selected, 1.0);
                    } else if hov {
                        gfx.fill_rounded_rect(sr, 5.0, pal.bg_hover);
                    }
                    gfx.draw_text(
                        olbl,
                        sr,
                        if *active { FontKey::Ui12Medium } else { FontKey::Ui12 },
                        if *active { pal.text_primary } else { pal.text_muted },
                        TextAlign::Center,
                    );
                    push_hit(app, sr, act.clone(), CursorKind::Pointer, None);
                }
            };

            seg_row(
                app,
                "Icon Style",
                iy,
                &[
                    ("Windows 11", app.settings.icon_style == IconStyle::Windows, HitAction::SettingsSetIconStyle(IconStyle::Windows)),
                    ("Minimal", app.settings.icon_style == IconStyle::Minimal, HitAction::SettingsSetIconStyle(IconStyle::Minimal)),
                ],
            );
            iy += 38.0;

            seg_row(
                app,
                "Icon Size",
                iy,
                &[
                    ("Compact", app.settings.icon_size == IconSizePreset::Compact, HitAction::SettingsSetIconSize(IconSizePreset::Compact)),
                    ("Default", app.settings.icon_size == IconSizePreset::Default, HitAction::SettingsSetIconSize(IconSizePreset::Default)),
                    ("Large", app.settings.icon_size == IconSizePreset::Large, HitAction::SettingsSetIconSize(IconSizePreset::Large)),
                ],
            );
            iy += 38.0;

            seg_row(
                app,
                "Row Density",
                iy,
                &[
                    ("Compact", app.settings.row_density == RowDensity::Compact, HitAction::SettingsSetRowDensity(RowDensity::Compact)),
                    ("Default", app.settings.row_density == RowDensity::Default, HitAction::SettingsSetRowDensity(RowDensity::Default)),
                    ("Relaxed", app.settings.row_density == RowDensity::Relaxed, HitAction::SettingsSetRowDensity(RowDensity::Relaxed)),
                ],
            );
            iy += 38.0;

            seg_row(
                app,
                "Theme",
                iy,
                &[
                    ("Dark Mica", pal.is_dark, HitAction::SettingsToggleTheme),
                    ("Light Mica", !pal.is_dark, HitAction::SettingsToggleTheme),
                ],
            );

            gfx.draw_text("Preferences", Rect::new(rx_col, mr.y + 56.0, right_w, 18.0), FontKey::Ui125Semi, pal.text_primary, TextAlign::Left);

            let toggles = [
                ("Image & video thumbnails", app.settings.show_thumbnails, HitAction::SettingsToggleThumbnails),
                ("Show hidden items", app.show_hidden, HitAction::SettingsToggleHidden),
                ("File name extensions", app.show_extensions, HitAction::MenuToggleExtensions),
                ("Show file sizes", app.show_file_sizes, HitAction::SettingsToggleFileSizes),
                ("Compute folder sizes", app.show_folder_sizes, HitAction::SettingsToggleFolderSizes),
                ("Color Tags column & sidebar", app.show_tags, HitAction::SettingsToggleTags),
                ("Drive storage in sidebar", app.settings.show_sidebar_drive_storage, HitAction::SettingsToggleSidebarDriveStorage),
                ("Open new tabs in dual pane", app.settings.open_tabs_in_dual_pane, HitAction::SettingsToggleOpenTabsDualPane),
                ("'Open in new pane' menu", app.settings.ctx_open_in_new_pane, HitAction::SettingsToggleCtxOpenInNewPane),
            ];
            let mut ty = mr.y + 84.0;
            for (label, enabled, action) in toggles {
                let row_r = Rect::new(rx_col, ty, right_w, 34.0);
                if modal_hovered(app, row_r) {
                    gfx.fill_rounded_rect(row_r, 6.0, pal.bg_hover);
                }
                gfx.draw_text(label, Rect::new(row_r.x + 8.0, row_r.y, row_r.w - 56.0, row_r.h), FontKey::Ui12, pal.text_body, TextAlign::Left);
                let sw_pill = Rect::new(row_r.x + row_r.w - 42.0, row_r.y + 8.0, 34.0, 18.0);
                gfx.fill_rounded_rect(sw_pill, 9.0, if enabled { theme::ACCENT_CYAN } else { pal.bg_input });
                if !enabled {
                    gfx.stroke_rounded_rect(sw_pill, 9.0, pal.border_subtle, 1.0);
                }
                let knob_x = if enabled { sw_pill.x + sw_pill.w - 15.0 } else { sw_pill.x + 3.0 };
                gfx.fill_rounded_rect(Rect::new(knob_x, sw_pill.y + 3.0, 12.0, 12.0), 6.0, Color::rgb(0xff, 0xff, 0xff));
                push_hit(app, row_r, action, CursorKind::Pointer, None);
                ty += 38.0;
            }

            let done_r = Rect::new(mr.x + mr.w - 98.0, mr.y + mh - 42.0, 78.0, 28.0);
            gfx.fill_rounded_rect(done_r, 6.0, pal.bg_selected);
            gfx.stroke_rounded_rect(done_r, 6.0, pal.border_selected, 1.0);
            gfx.draw_text("Done", done_r, FontKey::Ui125Semi, pal.text_primary, TextAlign::Center);
            push_hit(app, done_r, HitAction::ModalClose, CursorKind::Pointer, None);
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
    let pad_w = br.targets.len().to_string().len().max(2);

    let new_hl = if br.pattern_mode {
        let pat = br.pattern_input.text.as_str();
        if pat.is_empty() {
            base_stem.to_string()
        } else {
            let (yy, mm, dd, hh, min, sec) = crate::fs::format_local_date_parts(target.modified_unix);
            let num_str = format!("{:0width$}", idx + 1, width = pad_w);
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
        } else if br.ignore_case {
            replace_case_insensitive(base_stem, find, repl)
        } else {
            base_stem.replace(find, repl)
        };
        if br.sequential {
            s = format!("{s}_{:0width$}", idx + 1, width = pad_w);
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
        if token.contains(':') {
            continue;
        }
        let needle = token.to_ascii_lowercase();
        if needle.is_empty() {
            continue;
        }
        if let Some(pos) = lower_label.find(&needle) {
            raw_spans.push((pos, pos + needle.len()));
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

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::with_capacity(br.targets.len());
    let mut has_conflict = false;
    let mut changed_count = 0usize;
    for (i, t) in br.targets.iter().enumerate() {
        let p = compute_batch_preview(t, i, &br);
        if p.changed {
            changed_count += 1;
        }
        let key = p.full_name.to_ascii_lowercase();
        if p.full_name.trim().is_empty() || !seen.insert(key) {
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
    let apply_w = (gfx.measure_text(&apply_lbl, FontKey::Ui12Medium) + 20.0).max(70.0);
    let cancel_r = Rect::new(area.x + area.w - pad_x - cancel_w, y1, cancel_w, row_h);
    let apply_r = Rect::new(cancel_r.x - 4.0 - apply_w, y1, apply_w, row_h);

    let can_apply = changed_count > 0 && !has_conflict;
    let apply_hov = can_apply && ui_hovered(app, apply_r);
    if can_apply {
        gfx.fill_rounded_rect(
            apply_r,
            5.0,
            if apply_hov {
                Color::rgba(0x02, 0x84, 0xc7, 0.92)
            } else {
                Color::rgba(0x02, 0x84, 0xc7, 0.78)
            },
        );
        gfx.draw_text(&apply_lbl, apply_r, FontKey::Ui12Medium, Color::rgb(0xff, 0xff, 0xff), TextAlign::Center);
        push_hit(app, apply_r, HitAction::BatchRenameApply, CursorKind::Pointer, Some("Apply batch rename (Enter)"));
    } else {
        gfx.fill_rounded_rect(apply_r, 5.0, pal.bg_input);
        gfx.draw_text(&apply_lbl, apply_r, FontKey::Ui12, pal.text_dim, TextAlign::Center);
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

fn draw_toast(app: &mut VelumApp, gfx: &Renderer, workspace: Rect, win: Rect, pal: &Palette) {
    let (message, kind, created_at, expires_at) = match app.toast {
        Some(ref t) => (t.message.clone(), t.kind, t.created_at, t.expires_at),
        None => return,
    };
    let now = Instant::now();
    if now >= expires_at {
        return;
    }

    let elapsed = (now - created_at).as_secs_f32();
    let rem = (expires_at - now).as_secs_f32();
    let t_in = (elapsed / 0.18).clamp(0.0, 1.0);
    let ease_in = 1.0 - (1.0 - t_in).powi(3);
    let t_out = (rem / 0.22).clamp(0.0, 1.0);
    let ease_out = t_out * t_out * (3.0 - 2.0 * t_out);
    let alpha = ease_in * ease_out;
    let dy = 10.0 * (1.0 - ease_in) + 6.0 * (1.0 - ease_out);

    let pad_l = 14.0;
    let icon_w = 14.0;
    let gap_1 = 8.0;
    let text_w = gfx.measure_text(&message, FontKey::Ui12Medium);
    let gap_2 = 10.0;
    let close_w = 20.0;
    let pad_r = 8.0;

    let w = (pad_l + icon_w + gap_1 + text_w + gap_2 + close_w + pad_r)
        .clamp(96.0, (workspace.w - 32.0).max(96.0));
    let h = 30.0;
    let cx = if workspace.w > 120.0 {
        workspace.x + (workspace.w - w) * 0.5
    } else {
        (win.w - w) * 0.5
    };
    let r = Rect::new(cx.round(), (win.h - 68.0 + dy).round(), w, h);

    let (bg, border, text_col, close_col, close_hov_col, accent_col) = if pal.is_dark {
        let acc = match kind {
            ToastKind::Success => Color::rgb(0x34, 0xd3, 0x99),
            ToastKind::Error => Color::rgb(0xf8, 0x71, 0x71),
            ToastKind::Info => Color::rgb(0x38, 0xbd, 0xf8),
        };
        (
            Color::rgba(0x24, 0x25, 0x29, 0.95),
            Color::rgba(255, 255, 255, 0.08),
            Color::rgb(0xe4, 0xe4, 0xe7),
            Color::rgb(0x71, 0x71, 0x7a),
            Color::rgb(0xe4, 0xe4, 0xe7),
            acc,
        )
    } else {
        let acc = match kind {
            ToastKind::Success => Color::rgb(0x10, 0xb9, 0x81),
            ToastKind::Error => Color::rgb(0xef, 0x44, 0x44),
            ToastKind::Info => Color::rgb(0x02, 0x84, 0xc7),
        };
        (
            Color::rgba(0xff, 0xff, 0xff, 0.97),
            Color::rgba(0, 0, 0, 0.08),
            Color::rgb(0x27, 0x27, 0x2a),
            Color::rgb(0x71, 0x71, 0x7a),
            Color::rgb(0x18, 0x18, 0x1b),
            acc,
        )
    };

    gfx.fill_rounded_rect(r, 15.0, bg.with_alpha(bg.a * alpha));
    gfx.stroke_rounded_rect(r, 15.0, border.with_alpha(border.a * alpha), 1.0);

    let ix = r.x + pad_l;
    let iy = r.y + (h - icon_w) * 0.5;
    let icx = ix + icon_w * 0.5;

    let icon_col = accent_col.with_alpha(alpha);
    match kind {
        ToastKind::Success => {
            let s = icon_w / 24.0;
            let pts = [
                (ix + 4.0 * s, iy + 12.2 * s),
                (ix + 9.2 * s, iy + 17.4 * s),
                (ix + 20.0 * s, iy + 6.6 * s),
            ];
            gfx.stroke_polyline(&pts, icon_col, 1.65);
        }
        ToastKind::Error => {
            let s = icon_w / 24.0;
            let p1 = [(ix + 6.5 * s, iy + 6.5 * s), (ix + 17.5 * s, iy + 17.5 * s)];
            let p2 = [(ix + 17.5 * s, iy + 6.5 * s), (ix + 6.5 * s, iy + 17.5 * s)];
            gfx.stroke_polyline(&p1, icon_col, 1.65);
            gfx.stroke_polyline(&p2, icon_col, 1.65);
        }
        ToastKind::Info => {
            let icy = iy + icon_w * 0.5;
            let ring_col = if pal.is_dark {
                Color::rgba(255, 255, 255, 0.85 * alpha)
            } else {
                Color::rgba(0x27, 0x27, 0x2a, 0.8 * alpha)
            };
            gfx.stroke_ellipse(icx, icy, 6.2, 6.2, ring_col, 1.1);
            gfx.fill_ellipse(icx, icy - 2.6, 0.9, 0.9, icon_col);
            gfx.draw_round_line(icx, icy - 0.3, icx, icy + 3.2, icon_col, 1.3);
        }
    }

    let text_x = ix + icon_w + gap_1;
    let text_max_w = (r.x + r.w - pad_r - close_w - gap_2 - text_x).max(20.0);
    let text_r = Rect::new(text_x, r.y, text_max_w, h);
    gfx.draw_text(&message, text_r, FontKey::Ui12Medium, text_col.with_alpha(alpha), TextAlign::Left);

    let close_r = Rect::new(r.x + r.w - pad_r - close_w, r.y + (h - close_w) * 0.5, close_w, close_w);
    let c_hov = ui_hovered(app, close_r);
    if c_hov {
        let hov_fill = if pal.is_dark {
            Color::rgba(255, 255, 255, 0.10 * alpha)
        } else {
            Color::rgba(0, 0, 0, 0.07 * alpha)
        };
        gfx.fill_rounded_rect(close_r, close_w * 0.5, hov_fill);
    }
    let cc = if c_hov { close_hov_col } else { close_col }.with_alpha(alpha);
    let ccx = close_r.x + close_r.w * 0.5;
    let ccy = close_r.y + close_r.h * 0.5;
    gfx.draw_round_line(ccx - 3.2, ccy - 3.2, ccx + 3.2, ccy + 3.2, cc, 1.35);
    gfx.draw_round_line(ccx + 3.2, ccy - 3.2, ccx - 3.2, ccy + 3.2, cc, 1.35);
    push_hit(app, close_r, HitAction::ToastDismiss, CursorKind::Pointer, None);
}

fn draw_scrollbar(gfx: &Renderer, rect: Rect, content_h: f32, scroll_y: f32, pal: &Palette) {
    if content_h <= rect.h + 1.0 || rect.h <= 20.0 {
        return;
    }
    let ratio = (rect.h / content_h).clamp(0.08, 1.0);
    let thumb_h = (rect.h * ratio).max(26.0);
    let max_scroll = (content_h - rect.h).max(1.0);
    let progress = (scroll_y / max_scroll).clamp(0.0, 1.0);
    let thumb_y = rect.y + progress * (rect.h - thumb_h);
    let bar_r = Rect::new(rect.x + rect.w - 8.0, thumb_y + 2.0, 5.0, (thumb_h - 4.0).max(12.0));
    gfx.fill_rounded_rect(bar_r, 2.5, pal.scrollbar_thumb);
}

fn ensure_icon_for_entry(app: &mut VelumApp, entry: &FileEntry, is_grid: bool) {
    ensure_icon_for_entry_px(app, entry, if is_grid { 128 } else { 48 });
}

fn ensure_icon_for_entry_px(app: &mut VelumApp, entry: &FileEntry, size_px: i32) {
    app.queue_entry_icon(entry, size_px);
}

fn draw_entry_icon(app: &VelumApp, gfx: &Renderer, entry: &FileEntry, rect: Rect, size: f32, pal: &Palette) {
    draw_entry_icon_px(app, gfx, entry, rect, size, if size >= 40.0 { 128 } else { 48 }, pal);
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
    let item_opacity = if entry.is_hidden { 0.58 } else { 1.0 };

    if app.settings.icon_style == crate::theme::IconStyle::Windows {
        let thumb_key = format!("thumb:{}:{}", thumb_px, entry.path.to_string_lossy());
        let ext_low = entry.ext.as_str();
        let allow_media_thumb = app.settings.show_thumbnails
            || matches!(entry.kind, FileKind::App)
            || matches!(ext_low, "exe" | "lnk" | "url" | "ico" | "cur" | "msi" | "appx" | "msix");

        let bmp = if entry.is_dir {
            if is_non_empty_dir {
                app.icon_cache
                    .get(&thumb_key)
                    .or_else(|| app.icon_cache.get(&format!("thumb:256:{}", entry.path.to_string_lossy())))
                    .or_else(|| app.icon_cache.get("__folder_full_jumbo__"))
                    .or_else(|| app.icon_cache.get("__folder_jumbo__"))
                    .or_else(|| app.icon_cache.get("__folder_full_sm__"))
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
            } else {
                app.icon_cache
                    .get(&thumb_key)
                    .or_else(|| app.icon_cache.get(&format!("thumb:256:{}", entry.path.to_string_lossy())))
                    .or_else(|| app.icon_cache.get("__folder_jumbo__"))
                    .or_else(|| app.icon_cache.get("__folder_sm__"))
            }
        } else {
            let ext_lg = format!("ext_lg:{}", entry.ext);
            let ext_sm = format!("ext_sm:{}", entry.ext);
            let ext_bmp = app.icon_cache.get(&ext_lg).or_else(|| app.icon_cache.get(&ext_sm));
            if allow_media_thumb {
                app.icon_cache
                    .get(&format!("thumb:256:{}", entry.path.to_string_lossy()))
                    .or_else(|| app.icon_cache.get(&thumb_key))
                    .or(ext_bmp)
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

fn git_state_for_entry(pane: &PaneState, entry: &FileEntry) -> Option<GitFileState> {
    let git = pane.git.as_ref()?;
    if entry.is_dir {
        git.folder_dirty.get(&entry.path).copied()
    } else {
        git.statuses.get(&entry.path).copied()
    }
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
    let saved = app.settings.saved_network_locations.clone();
    let entries = app.panes[pane_idx].visible_entries.clone();
    let loading = app.panes[pane_idx].loading;
    let container = app.panes[pane_idx].network_container.clone();

    let x_pad = 30.0;
    let avail_w = (rect.w - x_pad * 2.0 - 10.0).max(240.0);
    let mut content_h = 84.0;
    if !saved.is_empty() && container.is_none() {
        content_h += 24.0 + saved.len() as f32 * 48.0 + 22.0;
    }
    if !entries.is_empty() {
        content_h += 24.0 + entries.len() as f32 * 48.0 + 22.0;
    }
    content_h += 28.0;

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
    push_hit(app, ref_r, HitAction::NavRefresh, CursorKind::Pointer, Some("Rescan network (F5)"));

    y += 23.0;
    gfx.draw_text(sub, Rect::new(lx, y, avail_w, 18.0), FontKey::Ui12, pal.text_muted, TextAlign::Left);
    y += 32.0;

    if loading {
        gfx.draw_text("Scanning network locations...", Rect::new(lx, y + 12.0, avail_w, 24.0), FontKey::Ui125, pal.text_dim, TextAlign::Left);
        return;
    }

    if (saved.is_empty() || container.is_some()) && entries.is_empty() {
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
        let btn_map = Rect::new(start_x, btn_y, w1, 30.0);
        let map_hov = ui_hovered(app, btn_map);
        gfx.fill_rounded_rect(btn_map, 7.0, if map_hov { pal.bg_selected } else { pal.bg_input });
        gfx.stroke_rounded_rect(btn_map, 7.0, pal.border_subtle, 1.0);
        gfx.draw_text("Map drive", btn_map, FontKey::Ui12, pal.text_primary, TextAlign::Center);
        push_hit(app, btn_map, HitAction::OpenNetworkConnectModal, CursorKind::Pointer, Some("Connect Share / Map Drive"));

        let btn_ftp = Rect::new(btn_map.x + w1 + gap, btn_y, w2, 30.0);
        let ftp_hov = ui_hovered(app, btn_ftp);
        if ftp_hov {
            gfx.fill_rounded_rect(btn_ftp, 7.0, pal.bg_hover);
        }
        gfx.draw_text("FTP / FTPS", btn_ftp, FontKey::Ui12, if ftp_hov { pal.text_primary } else { pal.text_secondary }, TextAlign::Center);
        push_hit(app, btn_ftp, HitAction::OpenFtpConnectModal, CursorKind::Pointer, Some("Connect FTP / FTPS Server"));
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
                push_hit(app, row, HitAction::NetworkOpenSaved(item.clone()), CursorKind::Pointer, Some("Click to connect"));

                if row_hov || rem_hov {
                    if rem_hov {
                        gfx.fill_rounded_rect(rem_r, 5.0, pal.bg_selected);
                    }
                    gfx.draw_text(theme::icons::CLOSE, rem_r, FontKey::Icon10, if rem_hov { pal.text_primary } else { pal.text_muted }, TextAlign::Center);
                }
                push_hit(app, rem_r, HitAction::NetworkRemoveSaved(item.clone()), CursorKind::Pointer, Some("Remove saved connection"));
            }
            y += 46.0;
        }
        y += 22.0;
    }

    if !entries.is_empty() {
        gfx.draw_text(
            if container.is_some() { "Shared folders" } else { "Connected & discovered" },
            Rect::new(lx, y, avail_w, 18.0),
            FontKey::Ui11,
            pal.text_dim,
            TextAlign::Left,
        );
        y += 22.0;
        for (idx, entry) in entries.iter().enumerate() {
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
                if is_mapped && (is_hov || disc_hov || is_sel) {
                    if disc_hov {
                        gfx.fill_rounded_rect(disc_r, 5.0, pal.bg_selected);
                    }
                    gfx.draw_text("Disconnect", disc_r, FontKey::Ui115, if disc_hov { theme::ACCENT_RED } else { pal.text_muted }, TextAlign::Center);
                    let drive_key = entry.path.to_string_lossy().trim_end_matches('\\').to_string();
                    push_hit(app, disc_r, HitAction::NetworkDisconnect(drive_key), CursorKind::Pointer, Some("Disconnect mapped drive"));
                } else {
                    gfx.draw_text(&entry.modified_label, Rect::new(lx + avail_w - 150.0, y, 150.0, 44.0), FontKey::Ui115, pal.text_dim, TextAlign::Right);
                }
                if idx + 1 < entries.len() && !is_hov && !is_sel && !disc_hov {
                    gfx.draw_line(text_x, y + 44.5, lx + avail_w, y + 44.5, pal.border_row, 1.0);
                }
                push_hit(app, row, HitAction::FileRow { pane_id: pane_idx, idx }, CursorKind::Pointer, Some("Double-click to open"));
            }
            y += 46.0;
        }
    }

    draw_scrollbar(gfx, rect, content_h, scroll_y, pal);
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

fn cloud_logo_key(name: &str, is_dark: bool) -> Option<&'static str> {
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
