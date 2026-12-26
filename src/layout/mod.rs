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
    last_key: Option<(u32, u32, u32, bool, bool, u32, bool)>,
    last_layout: ShellLayout,
}

impl ShellLayoutEngine {
    pub fn new() -> Self {
        Self {
            tree: TaffyTree::with_capacity(32),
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
    ) -> ShellLayout {
        let key = (
            win_w.to_bits(),
            win_h.to_bits(),
            sidebar_w.to_bits(),
            dual_pane,
            split_vertical,
            split_ratio.to_bits(),
            preview_open,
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
    ) -> Option<ShellLayout> {
        self.tree.clear();

        let effective_sidebar_w = if win_w < 500.0_f32 {
            0.0_f32
        } else if win_w < 740.0_f32 {
            sidebar_w.min(theme::SIDEBAR_WIDTH_COLLAPSED)
        } else {
            sidebar_w
        };

        let sidebar_node = self
            .tree
            .new_leaf(Style {
                size: Size {
                    width: length(effective_sidebar_w),
                    height: percent(1.0_f32),
                },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .ok()?;

        let tab_strip_node = self
            .tree
            .new_leaf(Style {
                flex_grow: 1.0_f32,
                min_size: Size {
                    width: length(48.0_f32),
                    height: auto(),
                },
                ..Default::default()
            })
            .ok()?;
        let win_controls_node = self
            .tree
            .new_leaf(Style {
                size: Size {
                    width: length(132.0_f32),
                    height: percent(1.0_f32),
                },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .ok()?;
        let tab_bar_node = self
            .tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size {
                        width: percent(1.0_f32),
                        height: length(theme::TAB_BAR_HEIGHT),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
                &[tab_strip_node, win_controls_node],
            )
            .ok()?;

        let nav_btns_node = self
            .tree
            .new_leaf(Style {
                size: Size {
                    width: length(88.0_f32),
                    height: length(28.0_f32),
                },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .ok()?;
        let address_node = self
            .tree
            .new_leaf(Style {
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
            })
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
        let search_node = self
            .tree
            .new_leaf(Style {
                size: Size {
                    width: length(search_w),
                    height: length(26.0_f32),
                },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .ok()?;
        let toolbar_node = self
            .tree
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
                    size: Size {
                        width: percent(1.0_f32),
                        height: length(theme::TOOLBAR_HEIGHT),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                },
                &[nav_btns_node, address_node, search_node],
            )
            .ok()?;

        let subtoolbar_node = self
            .tree
            .new_leaf(Style {
                size: Size {
                    width: percent(1.0_f32),
                    height: length(theme::SUBTOOLBAR_HEIGHT),
                },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .ok()?;

        let ratio = if dual_pane { split_ratio.clamp(0.2_f32, 0.8_f32) } else { 1.0_f32 };
        let pane_style = |grow: f32| Style {
            flex_grow: grow,
            flex_basis: length(0.0_f32),
            size: Size {
                width: if !dual_pane || !split_vertical { percent(1.0_f32) } else { auto() },
                height: if !dual_pane || split_vertical { percent(1.0_f32) } else { auto() },
            },
            min_size: Size {
                width: length(if dual_pane && split_vertical { 180.0_f32 } else { 0.0_f32 }),
                height: length(if dual_pane && !split_vertical { 120.0_f32 } else { 0.0_f32 }),
            },
            ..Default::default()
        };

        let pane_primary_node = self.tree.new_leaf(pane_style(ratio)).ok()?;

        let mut pane_children = vec![pane_primary_node];
        let (divider_node, pane_secondary_node) = if dual_pane {
            let div = self
                .tree
                .new_leaf(Style {
                    size: Size {
                        width: if split_vertical { length(6.0_f32) } else { percent(1.0_f32) },
                        height: if split_vertical { percent(1.0_f32) } else { length(6.0_f32) },
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                })
                .ok()?;
            let sec = self.tree.new_leaf(pane_style(1.0_f32 - ratio)).ok()?;
            pane_children.push(div);
            pane_children.push(sec);
            (Some(div), Some(sec))
        } else {
            (None, None)
        };

        let panes_container = self
            .tree
            .new_with_children(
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
                &pane_children,
            )
            .ok()?;

        let mut ws_children = vec![panes_container];
        let preview_node = if preview_open && win_w > 780.0_f32 {
            let n = self
                .tree
                .new_leaf(Style {
                    size: Size {
                        width: length(theme::PREVIEW_PANE_WIDTH),
                        height: percent(1.0_f32),
                    },
                    flex_shrink: 0.0_f32,
                    ..Default::default()
                })
                .ok()?;
            ws_children.push(n);
            Some(n)
        } else {
            None
        };

        let workspace_node = self
            .tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    flex_grow: 1.0_f32,
                    min_size: Size {
                        width: length(0.0_f32),
                        height: length(0.0_f32),
                    },
                    ..Default::default()
                },
                &ws_children,
            )
            .ok()?;

        let status_node = self
            .tree
            .new_leaf(Style {
                size: Size {
                    width: percent(1.0_f32),
                    height: length(theme::STATUS_BAR_HEIGHT),
                },
                flex_shrink: 0.0_f32,
                ..Default::default()
            })
            .ok()?;

        let main_col_node = self
            .tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Column,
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
                &[
                    tab_bar_node,
                    toolbar_node,
                    subtoolbar_node,
                    workspace_node,
                    status_node,
                ],
            )
            .ok()?;

        let root = self
            .tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size {
                        width: length(win_w.max(1.0)),
                        height: length(win_h.max(1.0)),
                    },
                    ..Default::default()
                },
                &[sidebar_node, main_col_node],
            )
            .ok()?;

        self.tree
            .compute_layout(
                root,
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

        let sidebar = abs(sidebar_node, 0.0, 0.0)?;
        let main_col = abs(main_col_node, 0.0, 0.0)?;
        let tab_bar = abs(tab_bar_node, main_col.x, main_col.y)?;
        let tab_strip = abs(tab_strip_node, tab_bar.x, tab_bar.y)?;
        let win_controls = abs(win_controls_node, tab_bar.x, tab_bar.y)?;
        let toolbar = abs(toolbar_node, main_col.x, main_col.y)?;
        let nav_btns = abs(nav_btns_node, toolbar.x, toolbar.y)?;
        let address_bar = abs(address_node, toolbar.x, toolbar.y)?;
        let search_box = abs(search_node, toolbar.x, toolbar.y)?;
        let subtoolbar = abs(subtoolbar_node, main_col.x, main_col.y)?;
        let workspace = abs(workspace_node, main_col.x, main_col.y)?;
        let panes_rect = abs(panes_container, workspace.x, workspace.y)?;
        let pane_primary = abs(pane_primary_node, panes_rect.x, panes_rect.y)?;
        let split_divider = match divider_node {
            Some(n) => Some(abs(n, panes_rect.x, panes_rect.y)?),
            None => None,
        };
        let pane_secondary = match pane_secondary_node {
            Some(n) => Some(abs(n, panes_rect.x, panes_rect.y)?),
            None => None,
        };
        let preview_pane = match preview_node {
            Some(n) => Some(abs(n, workspace.x, workspace.y)?),
            None => None,
        };
        let status_bar = abs(status_node, main_col.x, main_col.y)?;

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
