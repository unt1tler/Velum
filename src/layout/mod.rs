use taffy::prelude::*;

use crate::gfx::Rect;
use crate::theme;

#[derive(Clone, Copy, Debug, Default)]
pub struct ShellLayout {
    pub window: Rect,
    pub sidebar: Rect,
    pub main_col: Rect,
    pub tab_bar: Rect,
    pub tab_strip: Rect,
    pub win_controls: Rect,
    pub toolbar: Rect,
    pub nav_btns: Rect,
    pub address_bar: Rect,
    pub search_box: Rect,
    pub subtoolbar: Rect,
    pub workspace: Rect,
    pub pane_primary: Rect,
    pub split_divider: Option<Rect>,
    pub pane_secondary: Option<Rect>,
    pub preview_pane: Option<Rect>,
    pub status_bar: Rect,
}

pub struct ShellLayoutEngine {
    tree: TaffyTree<()>,
    root: NodeId,
    sidebar: NodeId,
    main_col: NodeId,
    tab_bar: NodeId,
    tab_strip: NodeId,
    win_controls: NodeId,
    toolbar: NodeId,
    nav_btns: NodeId,
    address: NodeId,
    search: NodeId,
    subtoolbar: NodeId,
    workspace: NodeId,
    panes_container: NodeId,
    pane_primary: NodeId,
    divider: NodeId,
    pane_secondary: NodeId,
    preview: NodeId,
    status: NodeId,
    last_key: Option<(u32, u32, u32, bool, bool, u32, bool, bool)>,
    last_layout: ShellLayout,
}

impl ShellLayoutEngine {
    pub fn new() -> Self {
        let mut tree = TaffyTree::with_capacity(24);
        let sidebar = tree
            .new_leaf(Style {
                size: Size { width: length(theme::SIDEBAR_WIDTH_OPEN), height: percent(1.0_f32) },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .expect("taffy sidebar");
        let tab_strip = tree
            .new_leaf(Style {
                flex_grow: 1.0_f32,
                min_size: Size { width: length(48.0_f32), height: auto() },
                ..Default::default()
            })
            .expect("taffy tab_strip");
        let win_controls = tree
            .new_leaf(Style {
                size: Size { width: length(132.0_f32), height: percent(1.0_f32) },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .expect("taffy win_controls");
        let tab_bar = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size { width: percent(1.0_f32), height: length(theme::TAB_BAR_HEIGHT) },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
                &[tab_strip, win_controls],
            )
            .expect("taffy tab_bar");
        let nav_btns = tree
            .new_leaf(Style {
                size: Size { width: length(88.0_f32), height: length(28.0_f32) },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .expect("taffy nav_btns");
        let address = tree
            .new_leaf(Style {
                flex_grow: 1.0_f32,
                size: Size { width: auto(), height: length(26.0_f32) },
                min_size: Size { width: length(72.0_f32), height: length(26.0_f32) },
                ..Default::default()
            })
            .expect("taffy address");
        let search = tree
            .new_leaf(Style {
                size: Size { width: length(248.0_f32), height: length(26.0_f32) },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .expect("taffy search");
        let toolbar = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    align_items: Some(AlignItems::Center),
                    padding: taffy::Rect {
                        left: length(12.0_f32),
                        right: length(12.0_f32),
                        top: length(0.0_f32),
                        bottom: length(0.0_f32),
                    },
                    size: Size { width: percent(1.0_f32), height: length(theme::TOOLBAR_HEIGHT) },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
                &[nav_btns, address, search],
            )
            .expect("taffy toolbar");
        let subtoolbar = tree
            .new_leaf(Style {
                size: Size { width: percent(1.0_f32), height: length(theme::SUBTOOLBAR_HEIGHT) },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .expect("taffy subtoolbar");
        let pane_primary = tree.new_leaf(Style::default()).expect("taffy pane_primary");
        let divider = tree.new_leaf(Style::default()).expect("taffy divider");
        let pane_secondary = tree.new_leaf(Style::default()).expect("taffy pane_secondary");
        let panes_container = tree
            .new_with_children(
                Style::default(),
                &[pane_primary, divider, pane_secondary],
            )
            .expect("taffy panes_container");
        let preview = tree.new_leaf(Style::default()).expect("taffy preview");
        let workspace = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    flex_grow: 1.0_f32,
                    min_size: Size { width: length(0.0_f32), height: length(0.0_f32) },
                    ..Default::default()
                },
                &[panes_container, preview],
            )
            .expect("taffy workspace");
        let status = tree
            .new_leaf(Style {
                size: Size { width: percent(1.0_f32), height: length(theme::STATUS_BAR_HEIGHT) },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .expect("taffy status");
        let main_col = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Column,
                    flex_grow: 1.0_f32,
                    size: Size { width: auto(), height: percent(1.0_f32) },
                    min_size: Size { width: length(0.0_f32), height: length(0.0_f32) },
                    ..Default::default()
                },
                &[tab_bar, toolbar, subtoolbar, workspace, status],
            )
            .expect("taffy main_col");
        let root = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size { width: length(1220.0_f32), height: length(760.0_f32) },
                    ..Default::default()
                },
                &[sidebar, main_col],
            )
            .expect("taffy root");

        Self {
            tree,
            root,
            sidebar,
            main_col,
            tab_bar,
            tab_strip,
            win_controls,
            toolbar,
            nav_btns,
            address,
            search,
            subtoolbar,
            workspace,
            panes_container,
            pane_primary,
            divider,
            pane_secondary,
            preview,
            status,
            last_key: None,
            last_layout: ShellLayout::default(),
        }
    }

    pub fn compute(
        &mut self,
        win_w: f32,
        win_h: f32,
        sidebar_w: f32,
        dual_pane: bool,
        split_vertical: bool,
        split_ratio: f32,
        preview_open: bool,
        show_status_bar: bool,
    ) -> ShellLayout {
        let key = (
            win_w.to_bits(),
            win_h.to_bits(),
            sidebar_w.to_bits(),
            dual_pane,
            split_vertical,
            split_ratio.to_bits(),
            preview_open,
            show_status_bar,
        );
        if self.last_key == Some(key) {
            return self.last_layout;
        }
        let Some(computed) = self.compute_taffy(
            win_w,
            win_h,
            sidebar_w,
            dual_pane,
            split_vertical,
            split_ratio,
            preview_open,
            show_status_bar,
        ) else {
            return self.last_layout;
        };
        self.last_key = Some(key);
        self.last_layout = computed;
        computed
    }

    fn compute_taffy(
        &mut self,
        win_w: f32,
        win_h: f32,
        sidebar_w: f32,
        dual_pane: bool,
        split_vertical: bool,
        split_ratio: f32,
        preview_open: bool,
        show_status_bar: bool,
    ) -> Option<ShellLayout> {
        let effective_sidebar_w = if win_w < 500.0_f32 {
            0.0_f32
        } else if win_w < 740.0_f32 {
            sidebar_w.min(theme::SIDEBAR_WIDTH_COLLAPSED)
        } else {
            sidebar_w
        };

        self.tree
            .set_style(
                self.sidebar,
                Style {
                    size: Size {
                        width: length(effective_sidebar_w),
                        height: percent(1.0_f32),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
            )
            .ok()?;

        self.tree
            .set_style(
                self.address,
                Style {
                    flex_grow: 1.0_f32,
                    size: Size {
                        width: auto(),
                        height: length(26.0_f32),
                    },
                    min_size: Size {
                        width: length(72.0_f32),
                        height: length(26.0_f32),
                    },
                    margin: taffy::Rect {
                        left: length(6.0_f32),
                        right: length(if win_w < 480.0_f32 { 0.0_f32 } else { 12.0_f32 }),
                        top: length(0.0_f32),
                        bottom: length(0.0_f32),
                    },
                    ..Default::default()
                },
            )
            .ok()?;

        let search_w = if win_w > 1100.0_f32 {
            248.0_f32
        } else if win_w >= 640.0_f32 {
            200.0_f32
        } else if win_w >= 480.0_f32 {
            136.0_f32
        } else {
            0.0_f32
        };
        self.tree
            .set_style(
                self.search,
                Style {
                    size: Size {
                        width: length(search_w),
                        height: length(26.0_f32),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
            )
            .ok()?;

        let ratio = if dual_pane { split_ratio.clamp(0.2_f32, 0.8_f32) } else { 1.0_f32 };
        let pane_style = |grow: f32, hidden: bool| Style {
            display: if hidden { Display::None } else { Display::Flex },
            flex_grow: grow,
            flex_basis: length(0.0_f32),
            size: Size {
                width: if !dual_pane || !split_vertical { percent(1.0_f32) } else { auto() },
                height: if !dual_pane || split_vertical { percent(1.0_f32) } else { auto() },
            },
            min_size: Size {
                width: length(if dual_pane && split_vertical { 180.0_f32 } else { 0.0_f32 }),
                height: length(0.0_f32),
            },
            ..Default::default()
        };

        self.tree.set_style(self.pane_primary, pane_style(ratio, false)).ok()?;
        self.tree
            .set_style(
                self.divider,
                Style {
                    display: if dual_pane { Display::Flex } else { Display::None },
                    size: Size {
                        width: if split_vertical { length(6.0_f32) } else { percent(1.0_f32) },
                        height: if split_vertical { percent(1.0_f32) } else { length(6.0_f32) },
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
            )
            .ok()?;
        self.tree
            .set_style(self.pane_secondary, pane_style(1.0_f32 - ratio, !dual_pane))
            .ok()?;
        self.tree
            .set_style(
                self.panes_container,
                Style {
                    flex_direction: if split_vertical { FlexDirection::Row } else { FlexDirection::Column },
                    flex_grow: 1.0_f32,
                    size: Size {
                        width: auto(),
                        height: percent(1.0_f32),
                    },
                    min_size: Size {
                        width: length(0.0_f32),
                        height: length(0.0_f32),
                    },
                    ..Default::default()
                },
            )
            .ok()?;

        let min_panes_w = if dual_pane && split_vertical { 366.0_f32 } else { 220.0_f32 };
        let show_preview = preview_open && win_w >= effective_sidebar_w + min_panes_w + theme::PREVIEW_PANE_WIDTH;
        self.tree
            .set_style(
                self.preview,
                Style {
                    display: if show_preview { Display::Flex } else { Display::None },
                    size: Size {
                        width: length(theme::PREVIEW_PANE_WIDTH),
                        height: percent(1.0_f32),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
            )
            .ok()?;

        self.tree
            .set_style(
                self.status,
                Style {
                    display: if show_status_bar { Display::Flex } else { Display::None },
                    size: Size {
                        width: percent(1.0_f32),
                        height: length(if show_status_bar { theme::STATUS_BAR_HEIGHT } else { 0.0_f32 }),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
            )
            .ok()?;

        self.tree
            .set_style(
                self.root,
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size {
                        width: length(win_w.max(1.0)),
                        height: length(win_h.max(1.0)),
                    },
                    ..Default::default()
                },
            )
            .ok()?;

        self.tree
            .compute_layout(
                self.root,
                Size {
                    width: AvailableSpace::Definite(win_w.max(1.0)),
                    height: AvailableSpace::Definite(win_h.max(1.0)),
                },
            )
            .ok()?;

        let abs = |node: NodeId, ox: f32, oy: f32| -> Option<Rect> {
            let l = self.tree.layout(node).ok()?;
            Some(Rect::new(ox + l.location.x, oy + l.location.y, l.size.width, l.size.height))
        };

        let sidebar = abs(self.sidebar, 0.0, 0.0)?;
        let main_col = abs(self.main_col, 0.0, 0.0)?;
        let tab_bar = abs(self.tab_bar, main_col.x, main_col.y)?;
        let tab_strip = abs(self.tab_strip, tab_bar.x, tab_bar.y)?;
        let win_controls = abs(self.win_controls, tab_bar.x, tab_bar.y)?;
        let toolbar = abs(self.toolbar, main_col.x, main_col.y)?;
        let nav_btns = abs(self.nav_btns, toolbar.x, toolbar.y)?;
        let address_bar = abs(self.address, toolbar.x, toolbar.y)?;
        let search_box = abs(self.search, toolbar.x, toolbar.y)?;
        let subtoolbar = abs(self.subtoolbar, main_col.x, main_col.y)?;
        let workspace = abs(self.workspace, main_col.x, main_col.y)?;
        let panes_rect = abs(self.panes_container, workspace.x, workspace.y)?;
        let pane_primary = abs(self.pane_primary, panes_rect.x, panes_rect.y)?;
        let split_divider = if dual_pane {
            Some(abs(self.divider, panes_rect.x, panes_rect.y)?)
        } else {
            None
        };
        let pane_secondary = if dual_pane {
            Some(abs(self.pane_secondary, panes_rect.x, panes_rect.y)?)
        } else {
            None
        };
        let preview_pane = if show_preview {
            Some(abs(self.preview, workspace.x, workspace.y)?)
        } else {
            None
        };
        let status_bar = abs(self.status, main_col.x, main_col.y)?;

        Some(ShellLayout {
            window: Rect::new(0.0, 0.0, win_w, win_h),
            sidebar,
            main_col,
            tab_bar,
            tab_strip,
            win_controls,
            toolbar,
            nav_btns,
            address_bar,
            search_box,
            subtoolbar,
            workspace,
            pane_primary,
            split_divider,
            pane_secondary,
            preview_pane,
            status_bar,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rect_valid(r: Rect, label: &str) {
        assert!(r.x.is_finite() && r.y.is_finite(), "{label} origin not finite: {r:?}");
        assert!(r.w.is_finite() && r.h.is_finite(), "{label} size not finite: {r:?}");
        assert!(r.w >= 0.0 && r.h >= 0.0, "{label} negative dims: {r:?}");
    }

    fn assert_inside(inner: Rect, outer: Rect, inner_name: &str, outer_name: &str) {
        assert!(
            inner.x + 0.5 >= outer.x
                && inner.y + 0.5 >= outer.y
                && inner.x + inner.w <= outer.x + outer.w + 0.5
                && inner.y + inner.h <= outer.y + outer.h + 0.5,
            "{inner_name} ({inner:?}) escapes {outer_name} ({outer:?})"
        );
    }

    #[test]
    fn multi_dpi_and_responsive_layout_matrix() {
        let mut engine = ShellLayoutEngine::new();

        let viewports: &[(f32, f32)] = &[
            (1280.0, 720.0),
            (1920.0, 1080.0),
            (1536.0, 864.0),
            (960.0, 640.0),
            (640.0, 480.0),
            (480.0, 400.0),
            (3440.0, 1440.0),
        ];
        let sidebar_widths = [theme::SIDEBAR_WIDTH_COLLAPSED, theme::SIDEBAR_WIDTH_OPEN];
        let bools = [false, true];

        for &(win_w, win_h) in viewports {
            for &sidebar_w in &sidebar_widths {
                for &dual_pane in &bools {
                    for &split_vertical in &bools {
                        for &preview_open in &bools {
                            for &show_status_bar in &bools {
                                let layout = engine.compute(
                                    win_w,
                                    win_h,
                                    sidebar_w,
                                    dual_pane,
                                    split_vertical,
                                    0.5,
                                    preview_open,
                                    show_status_bar,
                                );

                                assert_rect_valid(layout.window, "window");
                                assert_rect_valid(layout.sidebar, "sidebar");
                                assert_rect_valid(layout.main_col, "main_col");
                                assert_rect_valid(layout.tab_bar, "tab_bar");
                                assert_rect_valid(layout.tab_strip, "tab_strip");
                                assert_rect_valid(layout.win_controls, "win_controls");
                                assert_rect_valid(layout.toolbar, "toolbar");
                                assert_rect_valid(layout.nav_btns, "nav_btns");
                                assert_rect_valid(layout.address_bar, "address_bar");
                                assert_rect_valid(layout.search_box, "search_box");
                                assert_rect_valid(layout.subtoolbar, "subtoolbar");
                                assert_rect_valid(layout.workspace, "workspace");
                                assert_rect_valid(layout.pane_primary, "pane_primary");
                                assert_rect_valid(layout.status_bar, "status_bar");

                                assert!(
                                    layout.tab_strip.x + layout.tab_strip.w <= layout.win_controls.x + 0.5,
                                    "tab_strip overlaps win_controls at {win_w}x{win_h}"
                                );
                                assert!(
                                    layout.win_controls.x + layout.win_controls.w <= layout.tab_bar.x + layout.tab_bar.w + 0.5,
                                    "win_controls overflows tab_bar at {win_w}x{win_h}"
                                );
                                assert_inside(layout.tab_strip, layout.tab_bar, "tab_strip", "tab_bar");
                                assert_inside(layout.win_controls, layout.tab_bar, "win_controls", "tab_bar");

                                assert!(
                                    layout.nav_btns.x + layout.nav_btns.w <= layout.address_bar.x + 0.5,
                                    "nav_btns overlaps address_bar at {win_w}x{win_h}"
                                );
                                assert!(
                                    layout.address_bar.x + layout.address_bar.w <= layout.search_box.x + 0.5,
                                    "address_bar overlaps search_box at {win_w}x{win_h}"
                                );
                                assert_inside(layout.nav_btns, layout.toolbar, "nav_btns", "toolbar");
                                assert_inside(layout.address_bar, layout.toolbar, "address_bar", "toolbar");
                                assert_inside(layout.search_box, layout.toolbar, "search_box", "toolbar");

                                assert_inside(layout.pane_primary, layout.workspace, "pane_primary", "workspace");

                                if dual_pane {
                                    let div = layout.split_divider.expect("split_divider present");
                                    let sec = layout.pane_secondary.expect("pane_secondary present");
                                    assert_rect_valid(div, "split_divider");
                                    assert_rect_valid(sec, "pane_secondary");
                                    assert_inside(div, layout.workspace, "split_divider", "workspace");
                                    assert_inside(sec, layout.workspace, "pane_secondary", "workspace");
                                    if split_vertical {
                                        assert!(layout.pane_primary.x + layout.pane_primary.w <= div.x + 0.5);
                                        assert!(div.x + div.w <= sec.x + 0.5);
                                    } else {
                                        assert!(layout.pane_primary.y + layout.pane_primary.h <= div.y + 0.5);
                                        assert!(div.y + div.h <= sec.y + 0.5);
                                    }
                                } else {
                                    assert!(layout.split_divider.is_none());
                                    assert!(layout.pane_secondary.is_none());
                                }

                                if let Some(prev) = layout.preview_pane {
                                    assert_rect_valid(prev, "preview_pane");
                                    assert_inside(prev, layout.workspace, "preview_pane", "workspace");
                                    assert!(
                                        layout.pane_primary.x + layout.pane_primary.w <= prev.x + 0.5,
                                        "pane_primary overlaps preview_pane at {win_w}x{win_h}"
                                    );
                                    if let Some(sec) = layout.pane_secondary {
                                        assert!(
                                            sec.x + sec.w <= prev.x + 0.5,
                                            "pane_secondary overlaps preview_pane at {win_w}x{win_h}"
                                        );
                                    }
                                }

                                if show_status_bar {
                                    assert!((layout.status_bar.h - theme::STATUS_BAR_HEIGHT).abs() <= 0.5);
                                    assert!((layout.status_bar.y + layout.status_bar.h - win_h).abs() <= 0.5);
                                } else {
                                    assert!(layout.status_bar.h <= 0.5);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn responsive_sidebar_and_cache_consistency() {
        let mut engine = ShellLayoutEngine::new();
        let narrow = engine.compute(480.0, 400.0, theme::SIDEBAR_WIDTH_OPEN, false, true, 0.5, true, true);
        assert_eq!(narrow.sidebar.w, 0.0);
        assert!(narrow.preview_pane.is_none());

        let medium = engine.compute(640.0, 480.0, theme::SIDEBAR_WIDTH_OPEN, false, true, 0.5, true, true);
        assert_eq!(medium.sidebar.w, theme::SIDEBAR_WIDTH_COLLAPSED);

        let wide_first = engine.compute(1920.0, 1080.0, theme::SIDEBAR_WIDTH_OPEN, true, true, 0.35, true, true);
        let wide_cached = engine.compute(1920.0, 1080.0, theme::SIDEBAR_WIDTH_OPEN, true, true, 0.35, true, true);
        assert_eq!(wide_first.sidebar.w, theme::SIDEBAR_WIDTH_OPEN);
        assert!(wide_first.preview_pane.is_some());
        assert_eq!(wide_first.pane_primary.w, wide_cached.pane_primary.w);
        assert_eq!(wide_first.pane_secondary.map(|r| r.w), wide_cached.pane_secondary.map(|r| r.w));
    }
}
