//! Permanently read-only `Fleet View` pure UI renderer (`fn(&FleetViewSnapshot, &FleetViewState, &Config, Size) -> Grid`).
//!
//! Displays a multi-node Tailscale summary table above a 10-minute detail strip (CPU, Memory,
//! Disk, Network Braille graphs) rendered directly from each node's in-memory `Ring` history,
//! with clean blank gaps across sleep/offline spans and zero remote process/service actions.

use std::fmt::Write as _;

use btop_config::{Config, GraphSymbol};
use btop_model::{
    DEFAULT_AGENT_INTERVAL_SECS, DEFAULT_AGENT_RETENTION_MINS, DataState, FleetNodeSnapshot,
    FleetViewNode, FleetViewSnapshot, NodeSample, NodeStatus,
};
use btop_term::{Cell, Color, Grid, HitAction, Rect, Size};

use crate::cpu_box::format_uptime;
use crate::disk_view::format_rate_bytes_per_sec;
use crate::mem_box::format_mem_bytes;
use crate::theme::ThemePalette;
use crate::widgets::{draw_border_tag, draw_box_frame, draw_gapped_graph_with_gradient, fill_rect};

const MIN_FLEET_WIDTH: u16 = 40;
const MIN_FLEET_HEIGHT: u16 = 12;
const DETAIL_WINDOW_MS: u64 = DEFAULT_AGENT_RETENTION_MINS * 60 * 1000;

/// Interactive navigation and display state for the permanently read-only `Fleet View`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FleetViewState {
    pub selected: usize,
    pub scroll_offset: usize,
    /// Offset from UTC in seconds applied when formatting clock/last-seen timestamps.
    pub tz_offset_secs: i32,
    /// `true` when entered from local TUI via `Tab` (shows `[Tab:local]` return hint).
    pub can_toggle_local: bool,
    /// Pre-resolved `TrueColor` palette so rendering remains 100% pure.
    pub resolved_theme: Option<ThemePalette>,
}

impl FleetViewState {
    /// Clamps selection and scroll offset against `node_count` and `visible_rows`.
    pub fn clamp(&mut self, node_count: usize, visible_rows: usize) {
        let vis = visible_rows.max(1);
        if node_count == 0 {
            self.selected = 0;
            self.scroll_offset = 0;
            return;
        }
        self.selected = self.selected.min(node_count - 1);
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset.saturating_add(vis) {
            self.scroll_offset = self.selected.saturating_add(1).saturating_sub(vis);
        }
        let max_scroll = node_count.saturating_sub(vis);
        self.scroll_offset = self.scroll_offset.min(max_scroll);
    }

    pub fn move_up(&mut self, node_count: usize, visible_rows: usize) {
        self.selected = self.selected.saturating_sub(1);
        self.clamp(node_count, visible_rows);
    }

    pub fn move_down(&mut self, node_count: usize, visible_rows: usize) {
        if node_count > 0 {
            self.selected = (self.selected + 1).min(node_count - 1);
        }
        self.clamp(node_count, visible_rows);
    }

    pub fn page_up(&mut self, node_count: usize, visible_rows: usize) {
        let step = visible_rows.max(1);
        self.selected = self.selected.saturating_sub(step);
        self.clamp(node_count, visible_rows);
    }

    pub fn page_down(&mut self, node_count: usize, visible_rows: usize) {
        let step = visible_rows.max(1);
        if node_count > 0 {
            self.selected = self.selected.saturating_add(step).min(node_count - 1);
        }
        self.clamp(node_count, visible_rows);
    }

    pub fn home(&mut self, node_count: usize, visible_rows: usize) {
        self.selected = 0;
        self.clamp(node_count, visible_rows);
    }

    pub fn end(&mut self, node_count: usize, visible_rows: usize) {
        if node_count > 0 {
            self.selected = node_count - 1;
        }
        self.clamp(node_count, visible_rows);
    }

    pub fn select(&mut self, index: usize, node_count: usize, visible_rows: usize) {
        if node_count == 0 {
            return;
        }
        self.selected = index.min(node_count - 1);
        self.clamp(node_count, visible_rows);
    }
}

/// Computes the number of visible node rows inside the Fleet View summary table for `size`.
pub fn fleet_visible_rows(size: Size, node_count: usize) -> usize {
    if size.width < MIN_FLEET_WIDTH || size.height < MIN_FLEET_HEIGHT {
        return 0;
    }
    let table_h = compute_table_height(size.height, node_count);
    // 2 border rows + 1 column header row.
    usize::from(table_h.saturating_sub(3))
}

fn compute_table_height(total_height: u16, node_count: usize) -> u16 {
    let max_table = (total_height * 42 / 100).max(6);
    let desired = u16::try_from(node_count.saturating_add(4)).unwrap_or(max_table);
    desired
        .clamp(6, max_table)
        .min(total_height.saturating_sub(6))
}

/// Renders one complete, permanently read-only `Fleet View` frame as a pure function.
pub fn render_fleet_frame(
    snapshot: &FleetViewSnapshot,
    state: &FleetViewState,
    config: &Config,
    size: Size,
) -> Grid {
    let mut grid = Grid::new(size);
    let theme = state
        .resolved_theme
        .unwrap_or_else(|| ThemePalette::for_name(&config.color_theme, config.theme_background));

    if theme.main_bg != Color::Reset {
        fill_rect(
            &mut grid,
            Rect {
                x: 0,
                y: 0,
                width: size.width,
                height: size.height,
            },
            theme.main_fg,
            theme.main_bg,
        );
    }

    if size.width < MIN_FLEET_WIDTH || size.height < MIN_FLEET_HEIGHT {
        render_too_small(&mut grid, size, &theme);
        return grid;
    }

    let table_h = compute_table_height(size.height, snapshot.nodes.len());
    let table_rect = Rect {
        x: 0,
        y: 0,
        width: size.width,
        height: table_h,
    };
    let detail_rect = Rect {
        x: 0,
        y: table_h,
        width: size.width,
        height: size.height.saturating_sub(table_h),
    };

    render_fleet_table(&mut grid, table_rect, snapshot, state, config, &theme);
    render_selected_detail(&mut grid, detail_rect, snapshot, state, config, &theme);

    grid
}

fn render_too_small(grid: &mut Grid, size: Size, theme: &ThemePalette) {
    let msg = format!(
        "Terminal too small ({}x{}); need {}x{}",
        size.width, size.height, MIN_FLEET_WIDTH, MIN_FLEET_HEIGHT
    );
    let y = size.height / 2;
    let x = size
        .width
        .saturating_sub(u16::try_from(msg.chars().count()).unwrap_or(size.width))
        / 2;
    draw_text(
        grid,
        x,
        y,
        size.width.saturating_sub(x),
        &msg,
        theme.hi_fg,
        theme.main_bg,
        true,
    );
}

#[allow(clippy::too_many_lines)]
fn render_fleet_table(
    grid: &mut Grid,
    rect: Rect,
    snapshot: &FleetViewSnapshot,
    state: &FleetViewState,
    config: &Config,
    theme: &ThemePalette,
) {
    draw_box(
        grid,
        rect,
        "fleet",
        theme.net_box,
        theme.title,
        theme.main_bg,
        config.rounded_corners,
    );

    let mut online_count = 0usize;
    let mut stale_count = 0usize;
    let mut offline_count = 0usize;
    let mut incompat_count = 0usize;
    for node in &snapshot.nodes {
        if matches!(node.info.compatibility, DataState::Unavailable(_)) {
            incompat_count += 1;
        } else {
            match node.info.status {
                NodeStatus::Online => online_count += 1,
                NodeStatus::Stale => stale_count += 1,
                NodeStatus::Offline => offline_count += 1,
            }
        }
    }

    let summary_tag = if incompat_count > 0 {
        format!(
            "{online_count} on · {stale_count} stale · {offline_count} off · {incompat_count} incompat"
        )
    } else {
        format!("{online_count} on · {stale_count} stale · {offline_count} off")
    };
    let right_limit = rect.x.saturating_add(rect.width.saturating_sub(1));
    let clock_str = format_hhmmss(snapshot.captured_at_ms, state.tz_offset_secs);

    // Draw right-edge toggle/mode tag + clock first so we know exact free space for the summary.
    let mut cursor_right = right_limit.saturating_sub(1);
    if state.can_toggle_local {
        let tag_w = u16::try_from("Tab:local".len() + 2).unwrap_or(11);
        if cursor_right > rect.x.saturating_add(tag_w + 14) {
            let tag_x = cursor_right.saturating_sub(tag_w);
            if let Some(hit_rect) = draw_border_tag(
                grid,
                tag_x,
                rect.y,
                cursor_right,
                None,
                "Tab:local",
                theme.net_box,
                theme.main_fg,
                theme.hi_fg,
                theme.main_bg,
            ) {
                grid.hit_map.push(hit_rect, HitAction::ToggleFleetView);
                cursor_right = tag_x.saturating_sub(1);
            }
        }
    } else {
        let tag_w = u16::try_from("read-only".len() + 2).unwrap_or(11);
        if cursor_right > rect.x.saturating_add(tag_w + 14) {
            let tag_x = cursor_right.saturating_sub(tag_w);
            let _ = draw_border_tag(
                grid,
                tag_x,
                rect.y,
                cursor_right,
                None,
                "read-only",
                theme.net_box,
                theme.inactive_fg,
                theme.hi_fg,
                theme.main_bg,
            );
            cursor_right = tag_x.saturating_sub(1);
        }
    }

    let clock_w = u16::try_from(clock_str.len() + 2).unwrap_or(10);
    if cursor_right > rect.x.saturating_add(clock_w + 14) {
        let clock_x = cursor_right.saturating_sub(clock_w);
        let _ = draw_border_tag(
            grid,
            clock_x,
            rect.y,
            cursor_right,
            None,
            &clock_str,
            theme.net_box,
            theme.title,
            theme.hi_fg,
            theme.main_bg,
        );
        cursor_right = clock_x.saturating_sub(1);
    }

    let summary_x = rect.x.saturating_add(11);
    if cursor_right > summary_x.saturating_add(6) {
        let _ = draw_border_tag(
            grid,
            summary_x,
            rect.y,
            cursor_right,
            None,
            &summary_tag,
            theme.net_box,
            theme.main_fg,
            theme.hi_fg,
            theme.main_bg,
        );
    }

    let inner_x = rect.x.saturating_add(1);
    let inner_w = rect.width.saturating_sub(2);
    let header_y = rect.y.saturating_add(1);
    let cols = TableColumns::for_width(inner_w);

    draw_table_header(grid, inner_x, header_y, cols, theme);

    let visible_rows = usize::from(rect.height.saturating_sub(3));
    if snapshot.nodes.is_empty() {
        if visible_rows > 0 {
            draw_text(
                grid,
                inner_x.saturating_add(1),
                header_y.saturating_add(1),
                inner_w.saturating_sub(2),
                "No fleet nodes configured. Set fleet_nodes in btop.conf or pass --nodes <list>.",
                theme.inactive_fg,
                theme.main_bg,
                false,
            );
        }
        return;
    }

    let selected = state.selected.min(snapshot.nodes.len() - 1);
    let max_scroll = snapshot.nodes.len().saturating_sub(visible_rows.max(1));
    let scroll = state.scroll_offset.min(max_scroll);

    for row_offset in 0..visible_rows {
        let node_idx = scroll + row_offset;
        let Some(node) = snapshot.nodes.get(node_idx) else {
            break;
        };
        let row_y = header_y.saturating_add(1 + u16::try_from(row_offset).unwrap_or(0));
        let is_selected = node_idx == selected;
        draw_node_row(
            grid,
            inner_x,
            row_y,
            inner_w,
            cols,
            node,
            is_selected,
            state.tz_offset_secs,
            config.base_10_sizes,
            theme,
        );
        grid.hit_map.push(
            Rect {
                x: inner_x,
                y: row_y,
                width: inner_w,
                height: 1,
            },
            HitAction::SelectFleetNode(node_idx),
        );
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_field_names)]
struct TableColumns {
    status_w: u16,
    name_w: u16,
    os_w: u16,
    cpu_w: u16,
    spark_w: u16,
    mem_w: u16,
    disk_w: u16,
    net_w: u16,
    info_w: u16,
}

impl TableColumns {
    fn for_width(inner_w: u16) -> Self {
        if inner_w >= 145 {
            // Wide tier: fixed(111) + 8 separators(8) + spark(min 12) + name(min 14) = 145.
            let status_w = 9;
            let os_w = 11;
            let cpu_w = 7;
            let mem_w = 18;
            let disk_w = 24;
            let net_w = 22;
            let info_w = 20;
            let fixed = status_w + os_w + cpu_w + mem_w + disk_w + net_w + info_w + 8;
            let flex = inner_w.saturating_sub(fixed);
            let spark_w = (flex / 3).clamp(12, 24);
            let name_w = flex.saturating_sub(spark_w).max(14);
            Self {
                status_w,
                name_w,
                os_w,
                cpu_w,
                spark_w,
                mem_w,
                disk_w,
                net_w,
                info_w,
            }
        } else if inner_w >= 114 {
            // Medium tier: fixed(96) + 8 separators(8) + name(min 10) = 114.
            let status_w = 9;
            let os_w = 11;
            let cpu_w = 7;
            let spark_w = 8;
            let mem_w = 15;
            let disk_w = 15;
            let net_w = 17;
            let info_w = 14;
            let used = status_w + os_w + cpu_w + spark_w + mem_w + disk_w + net_w + info_w + 8;
            let name_w = inner_w.saturating_sub(used).max(10);
            Self {
                status_w,
                name_w,
                os_w,
                cpu_w,
                spark_w,
                mem_w,
                disk_w,
                net_w,
                info_w,
            }
        } else if inner_w >= 71 {
            // Compact 80-column tier: fixed(57) + 6 separators(6) + name(min 8) = 71.
            let status_w = 6;
            let cpu_w = 6;
            let mem_w = 12;
            let disk_w = 6;
            let net_w = 16;
            let info_w = 11;
            let used = status_w + cpu_w + mem_w + disk_w + net_w + info_w + 6;
            let name_w = inner_w.saturating_sub(used).max(8);
            Self {
                status_w,
                name_w,
                os_w: 0,
                cpu_w,
                spark_w: 0,
                mem_w,
                disk_w,
                net_w,
                info_w,
            }
        } else {
            // Ultra-compact tier for 40..72 column terminals: fixed(26) + 4 separators(4) + name(min 6) = 36 <= 38.
            let status_w = 5;
            let cpu_w = 6;
            let mem_w = 5;
            let info_w = 10;
            let used = status_w + cpu_w + mem_w + info_w + 4;
            let name_w = inner_w.saturating_sub(used).max(6);
            Self {
                status_w,
                name_w,
                os_w: 0,
                cpu_w,
                spark_w: 0,
                mem_w,
                disk_w: 0,
                net_w: 0,
                info_w,
            }
        }
    }

    #[cfg(test)]
    fn total_allocated_width(self) -> u16 {
        let mut total =
            self.status_w + 1 + self.name_w + 1 + self.cpu_w + 1 + self.mem_w + 1 + self.info_w;
        if self.os_w > 0 {
            total += self.os_w + 1;
        }
        if self.spark_w > 0 {
            total += self.spark_w + 1;
        }
        if self.disk_w > 0 {
            total += self.disk_w + 1;
        }
        if self.net_w > 0 {
            total += self.net_w + 1;
        }
        total
    }
}

fn draw_table_header(grid: &mut Grid, x0: u16, y: u16, cols: TableColumns, theme: &ThemePalette) {
    let mut x = x0;
    let fg = theme.title;
    let bg = theme.main_bg;

    draw_text(grid, x, y, cols.status_w, "STATE", fg, bg, true);
    x = x.saturating_add(cols.status_w + 1);
    draw_text(grid, x, y, cols.name_w, "NODE", fg, bg, true);
    x = x.saturating_add(cols.name_w + 1);
    if cols.os_w > 0 {
        draw_text(grid, x, y, cols.os_w, "OS/ARCH", fg, bg, true);
        x = x.saturating_add(cols.os_w + 1);
    }
    draw_text_right(grid, x, y, cols.cpu_w, "CPU", fg, bg, true);
    x = x.saturating_add(cols.cpu_w + 1);
    if cols.spark_w > 0 {
        draw_text(grid, x, y, cols.spark_w, "TREND", fg, bg, true);
        x = x.saturating_add(cols.spark_w + 1);
    }
    draw_text_right(grid, x, y, cols.mem_w, "MEMORY", fg, bg, true);
    x = x.saturating_add(cols.mem_w + 1);
    if cols.disk_w > 0 {
        draw_text_right(grid, x, y, cols.disk_w, "DISK", fg, bg, true);
        x = x.saturating_add(cols.disk_w + 1);
    }
    if cols.net_w > 0 {
        draw_text_right(grid, x, y, cols.net_w, "NET RX/TX", fg, bg, true);
        x = x.saturating_add(cols.net_w + 1);
    }
    draw_text_right(grid, x, y, cols.info_w, "UPTIME", fg, bg, true);
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn draw_node_row(
    grid: &mut Grid,
    x0: u16,
    y: u16,
    inner_w: u16,
    cols: TableColumns,
    node: &FleetViewNode,
    is_selected: bool,
    tz_offset_secs: i32,
    base_10_sizes: bool,
    theme: &ThemePalette,
) {
    let row_bg = if is_selected {
        theme.selected_bg
    } else {
        theme.main_bg
    };
    let base_fg = if is_selected {
        theme.selected_fg
    } else {
        theme.main_fg
    };
    let dim_fg = if is_selected {
        theme.selected_fg
    } else {
        theme.inactive_fg
    };

    if is_selected {
        for dx in 0..inner_w {
            grid.set(
                x0.saturating_add(dx),
                y,
                Cell {
                    ch: ' ',
                    fg: base_fg,
                    bg: row_bg,
                    bold: false,
                    continuation: false,
                },
            );
        }
    }

    let info = &node.info;
    let is_incompat = matches!(info.compatibility, DataState::Unavailable(_));
    let (badge, badge_fg) = if is_incompat {
        (
            if cols.status_w >= 8 {
                "✕ INCOMP"
            } else {
                "✕ INC"
            },
            theme.cpu_gradient(100.0),
        )
    } else {
        match info.status {
            NodeStatus::Online => (
                if cols.status_w >= 8 {
                    "● ONLINE"
                } else {
                    "● ON"
                },
                theme.cpu_gradient(15.0),
            ),
            NodeStatus::Stale => (
                if cols.status_w >= 8 {
                    "◐ STALE"
                } else {
                    "◐ STL"
                },
                theme.cpu_gradient(62.0),
            ),
            NodeStatus::Offline => (
                if cols.status_w >= 9 {
                    "○ OFFLINE"
                } else {
                    "○ OFF"
                },
                theme.cpu_gradient(92.0),
            ),
        }
    };

    let mut x = x0;
    let effective_badge_fg = if is_selected { base_fg } else { badge_fg };
    draw_text(
        grid,
        x,
        y,
        cols.status_w,
        badge,
        effective_badge_fg,
        row_bg,
        true,
    );
    x = x.saturating_add(cols.status_w + 1);

    let name_fg = if is_selected {
        base_fg
    } else if info.status == NodeStatus::Offline {
        dim_fg
    } else {
        theme.title
    };
    draw_text(
        grid,
        x,
        y,
        cols.name_w,
        &truncate_label(&info.name, usize::from(cols.name_w)),
        name_fg,
        row_bg,
        is_selected,
    );
    x = x.saturating_add(cols.name_w + 1);

    if cols.os_w > 0 {
        let os_arch = format_os_arch(info.os.as_deref(), info.arch.as_deref());
        draw_text(grid, x, y, cols.os_w, &os_arch, dim_fg, row_bg, false);
        x = x.saturating_add(cols.os_w + 1);
    }

    let sample = info.latest.as_ref();
    let dimmed_row = info.status == NodeStatus::Offline || is_incompat;

    // CPU %
    let (cpu_text, cpu_fg) = match sample.map(|s| &s.cpu_busy_pct) {
        Some(DataState::Available(pct) | DataState::Stale { value: pct, .. }) if !is_incompat => {
            let color = if is_selected {
                base_fg
            } else if dimmed_row {
                dim_fg
            } else {
                theme.cpu_gradient(*pct)
            };
            (format!("{pct:>5.1}%"), color)
        }
        Some(DataState::WarmingUp) if !is_incompat => ("  ..".to_owned(), dim_fg),
        _ => ("   -".to_owned(), dim_fg),
    };
    draw_text_right(
        grid,
        x,
        y,
        cols.cpu_w,
        &cpu_text,
        cpu_fg,
        row_bg,
        is_selected,
    );
    x = x.saturating_add(cols.cpu_w + 1);

    // Inline CPU sparkline
    if cols.spark_w > 0 {
        let spark = if is_incompat || node.history.is_empty() {
            String::new()
        } else {
            render_cpu_sparkline(&node.history, usize::from(cols.spark_w))
        };
        let spark_fg = if is_selected {
            base_fg
        } else if dimmed_row {
            dim_fg
        } else {
            theme.cpu_gradient(35.0)
        };
        draw_text(grid, x, y, cols.spark_w, &spark, spark_fg, row_bg, false);
        x = x.saturating_add(cols.spark_w + 1);
    }

    // Memory
    let (mem_text, mem_fg) = match sample {
        Some(s) if !is_incompat && s.mem_total_bytes > 0 => {
            #[allow(clippy::cast_precision_loss)]
            let pct =
                (s.mem_used_bytes as f32 / s.mem_total_bytes as f32 * 100.0).clamp(0.0, 100.0);
            let txt = if cols.mem_w >= 15 {
                format!(
                    "{}/{}",
                    format_compact_bytes(s.mem_used_bytes, base_10_sizes),
                    format_compact_bytes(s.mem_total_bytes, base_10_sizes)
                )
            } else if cols.mem_w >= 10 {
                format!(
                    "{} {:>2.0}%",
                    format_compact_bytes(s.mem_used_bytes, base_10_sizes),
                    pct
                )
            } else {
                format!("{pct:>3.0}%")
            };
            let fg = if is_selected {
                base_fg
            } else if dimmed_row {
                dim_fg
            } else {
                theme.used_gradient(pct)
            };
            (txt, fg)
        }
        _ => ("-".to_owned(), dim_fg),
    };
    draw_text_right(grid, x, y, cols.mem_w, &mem_text, mem_fg, row_bg, false);
    x = x.saturating_add(cols.mem_w + 1);

    // Disk worst % + optional R/W rate
    if cols.disk_w > 0 {
        let (disk_text, disk_fg) = match sample {
            Some(s) if !is_incompat => {
                let pct_opt = match &s.disk_max_used_pct {
                    DataState::Available(p) | DataState::Stale { value: p, .. } => Some(*p),
                    _ => None,
                };
                let io_opt = match &s.disk_io {
                    DataState::Available(r) | DataState::Stale { value: r, .. } => Some(r),
                    _ => None,
                };
                let txt = match (pct_opt, io_opt) {
                    (Some(p), Some(io)) if cols.disk_w >= 20 => format!(
                        "{p:>2.0}% R{} W{}",
                        format_compact_rate(io.read_bytes_per_sec),
                        format_compact_rate(io.write_bytes_per_sec)
                    ),
                    (Some(p), Some(io)) if cols.disk_w >= 14 => format!(
                        "{p:>2.0}% {}",
                        format_compact_rate(
                            io.read_bytes_per_sec.saturating_add(io.write_bytes_per_sec)
                        )
                    ),
                    (Some(p), _) => format!("{p:>3.0}%"),
                    (None, _) => "-".to_owned(),
                };
                let fg = if is_selected {
                    base_fg
                } else if dimmed_row {
                    dim_fg
                } else {
                    pct_opt.map_or(dim_fg, |p| theme.cpu_gradient(p))
                };
                (txt, fg)
            }
            _ => ("-".to_owned(), dim_fg),
        };
        draw_text_right(grid, x, y, cols.disk_w, &disk_text, disk_fg, row_bg, false);
        x = x.saturating_add(cols.disk_w + 1);
    }

    // Network RX/TX
    if cols.net_w > 0 {
        let net_text = match sample.map(|s| &s.net_io) {
            Some(DataState::Available(net) | DataState::Stale { value: net, .. })
                if !is_incompat =>
            {
                format!(
                    "▼{} ▲{}",
                    format_compact_rate(net.rx_bytes_per_sec),
                    format_compact_rate(net.tx_bytes_per_sec)
                )
            }
            Some(DataState::WarmingUp) if !is_incompat => "..".to_owned(),
            _ => "-".to_owned(),
        };
        let net_fg = if is_selected {
            base_fg
        } else if dimmed_row {
            dim_fg
        } else {
            theme.download_stops().sample(35.0)
        };
        draw_text_right(grid, x, y, cols.net_w, &net_text, net_fg, row_bg, false);
        x = x.saturating_add(cols.net_w + 1);
    }

    // Uptime / Stale age / Offline last-seen / Incompatible reason
    let (info_text, info_fg) = if is_incompat {
        (
            truncate_label("incompatible agent", usize::from(cols.info_w)),
            if is_selected {
                base_fg
            } else {
                theme.cpu_gradient(100.0)
            },
        )
    } else {
        match info.status {
            NodeStatus::Online => (
                sample.map_or_else(|| "-".to_owned(), |s| format_short_uptime(s.uptime_secs)),
                if is_selected { base_fg } else { dim_fg },
            ),
            NodeStatus::Stale => {
                let age = format_age_ms(info.sample_age_ms.unwrap_or(0));
                (
                    format!("stale {age}"),
                    if is_selected {
                        base_fg
                    } else {
                        theme.cpu_gradient(65.0)
                    },
                )
            }
            NodeStatus::Offline => {
                let txt = info.last_seen_ms.map_or_else(
                    || "unreachable".to_owned(),
                    |ts| format!("seen {}", format_hhmm(ts, tz_offset_secs)),
                );
                (txt, dim_fg)
            }
        }
    };
    draw_text_right(grid, x, y, cols.info_w, &info_text, info_fg, row_bg, false);
}

#[allow(clippy::too_many_lines)]
fn render_selected_detail(
    grid: &mut Grid,
    rect: Rect,
    snapshot: &FleetViewSnapshot,
    state: &FleetViewState,
    config: &Config,
    theme: &ThemePalette,
) {
    let selected = snapshot
        .nodes
        .get(state.selected.min(snapshot.nodes.len().saturating_sub(1)));

    let title = selected.map_or_else(
        || "detail".to_owned(),
        |n| {
            let status = if matches!(n.info.compatibility, DataState::Unavailable(_)) {
                "incompatible"
            } else {
                match n.info.status {
                    NodeStatus::Online => "online",
                    NodeStatus::Stale => "stale",
                    NodeStatus::Offline => "offline",
                }
            };
            format!("{} · {status} · 10m", n.info.name)
        },
    );

    draw_box(
        grid,
        rect,
        &title,
        theme.cpu_box,
        theme.title,
        theme.main_bg,
        config.rounded_corners,
    );

    // Bottom border read-only footer hint.
    let footer_hint = if state.can_toggle_local {
        "↑/↓ select · Tab local · q quit"
    } else {
        "↑/↓ select · read-only · q quit"
    };
    let footer_y = rect.y.saturating_add(rect.height.saturating_sub(1));
    let footer_w = u16::try_from(footer_hint.chars().count() + 2).unwrap_or(32);
    if rect.width > footer_w + 4 {
        let fx = rect.x.saturating_add(rect.width - footer_w - 2);
        let _ = draw_border_tag(
            grid,
            fx,
            footer_y,
            rect.x.saturating_add(rect.width - 1),
            None,
            footer_hint,
            theme.cpu_box,
            theme.inactive_fg,
            theme.hi_fg,
            theme.main_bg,
        );
    }

    let Some(node) = selected else {
        return;
    };

    // Right-edge metadata tag on top border of detail box.
    let meta_tag = detail_meta_tag(&node.info, state.tz_offset_secs);
    let meta_w = u16::try_from(meta_tag.chars().count() + 2).unwrap_or(24);
    let title_end = rect
        .x
        .saturating_add(u16::try_from(title.chars().count() + 6).unwrap_or(20));
    let max_x = rect.x.saturating_add(rect.width.saturating_sub(1));
    if max_x > title_end.saturating_add(meta_w + 2) {
        let _ = draw_border_tag(
            grid,
            max_x.saturating_sub(meta_w + 1),
            rect.y,
            max_x.saturating_sub(1),
            None,
            &meta_tag,
            theme.cpu_box,
            theme.main_fg,
            theme.hi_fg,
            theme.main_bg,
        );
    }

    let inner = Rect {
        x: rect.x.saturating_add(1),
        y: rect.y.saturating_add(1),
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    };
    if inner.width < 12 || inner.height < 3 {
        return;
    }

    if let DataState::Unavailable(ref reason) = node.info.compatibility {
        draw_text(
            grid,
            inner.x.saturating_add(1),
            inner.y.saturating_add(1),
            inner.width.saturating_sub(2),
            &format!(
                "Agent on '{}' is incompatible ({reason}; reported schema v{}, expected v{}).",
                node.info.name,
                node.info.schema_version.unwrap_or(0),
                btop_model::FLEET_SCHEMA_VERSION
            ),
            theme.cpu_gradient(100.0),
            theme.main_bg,
            true,
        );
        return;
    }

    if node.history.is_empty() {
        let reason = node
            .info
            .last_error
            .as_deref()
            .unwrap_or("waiting for initial samples from agent");
        draw_text(
            grid,
            inner.x.saturating_add(1),
            inner.y.saturating_add(1),
            inner.width.saturating_sub(2),
            &format!("No retained samples for '{}': {reason}", node.info.name),
            theme.inactive_fg,
            theme.main_bg,
            false,
        );
        return;
    }

    let interval_ms = node
        .info
        .interval_ms
        .unwrap_or(DEFAULT_AGENT_INTERVAL_SECS * 1000)
        .max(1_000);
    let newest_ts = node.history.last().map_or(0, |s| s.timestamp_ms);
    let trailing_age_ms = if node.info.status == NodeStatus::Online {
        0
    } else {
        node.info.sample_age_ms.unwrap_or(0)
    };
    let window_end_ms = newest_ts.saturating_add(trailing_age_ms);

    // 2x2 layout (CPU | Memory on top row; Disk | Network on bottom row) when tall enough,
    // or 4 side-by-side panes when short (`height < 8`).
    if inner.height >= 8 {
        let top_h = inner.height / 2;
        let bot_h = inner.height.saturating_sub(top_h);
        let left_w = inner.width / 2;
        let right_w = inner.width.saturating_sub(left_w);

        let cpu_rect = Rect {
            x: inner.x,
            y: inner.y,
            width: left_w,
            height: top_h,
        };
        let mem_rect = Rect {
            x: inner.x.saturating_add(left_w),
            y: inner.y,
            width: right_w,
            height: top_h,
        };
        let disk_rect = Rect {
            x: inner.x,
            y: inner.y.saturating_add(top_h),
            width: left_w,
            height: bot_h,
        };
        let net_rect = Rect {
            x: inner.x.saturating_add(left_w),
            y: inner.y.saturating_add(top_h),
            width: right_w,
            height: bot_h,
        };

        render_cpu_detail_pane(
            grid,
            cpu_rect,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
        render_mem_detail_pane(
            grid,
            mem_rect,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
        render_disk_detail_pane(
            grid,
            disk_rect,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
        render_net_detail_pane(
            grid,
            net_rect,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
    } else {
        let q = inner.width / 4;
        let r0 = Rect {
            x: inner.x,
            y: inner.y,
            width: q,
            height: inner.height,
        };
        let r1 = Rect {
            x: inner.x.saturating_add(q),
            y: inner.y,
            width: q,
            height: inner.height,
        };
        let r2 = Rect {
            x: inner.x.saturating_add(q * 2),
            y: inner.y,
            width: q,
            height: inner.height,
        };
        let r3 = Rect {
            x: inner.x.saturating_add(q * 3),
            y: inner.y,
            width: inner.width.saturating_sub(q * 3),
            height: inner.height,
        };
        render_cpu_detail_pane(
            grid,
            r0,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
        render_mem_detail_pane(
            grid,
            r1,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
        render_disk_detail_pane(
            grid,
            r2,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
        render_net_detail_pane(
            grid,
            r3,
            &node.history,
            interval_ms,
            window_end_ms,
            config,
            theme,
        );
    }
}

fn render_cpu_detail_pane(
    grid: &mut Grid,
    rect: Rect,
    history: &[NodeSample],
    interval_ms: u64,
    window_end_ms: u64,
    config: &Config,
    theme: &ThemePalette,
) {
    let latest_pct = history.last().and_then(|s| match s.cpu_busy_pct {
        DataState::Available(v) | DataState::Stale { value: v, .. } => Some(v),
        _ => None,
    });
    let summary = latest_pct.map_or_else(|| "warming up".to_owned(), |v| format!("{v:.1}%"));
    let graph_rect = draw_sub_pane_frame(
        grid,
        rect,
        "CPU",
        &summary,
        theme.cpu_box,
        config.rounded_corners,
        theme,
    );
    let cols = graph_sub_columns(graph_rect.width, config.graph_symbol);
    let buckets = build_timeline_buckets(history, interval_ms, window_end_ms, cols, |s| {
        match s.cpu_busy_pct {
            DataState::Available(v) | DataState::Stale { value: v, .. } => {
                Some(v.clamp(0.0, 100.0))
            }
            _ => None,
        }
    });
    draw_gapped_graph_with_gradient(
        grid,
        graph_rect,
        &buckets,
        config.graph_symbol,
        theme.cpu_stops(),
        theme,
    );
}

fn render_mem_detail_pane(
    grid: &mut Grid,
    rect: Rect,
    history: &[NodeSample],
    interval_ms: u64,
    window_end_ms: u64,
    config: &Config,
    theme: &ThemePalette,
) {
    let summary = history.last().map_or_else(
        || "-".to_owned(),
        |s| {
            if s.mem_total_bytes == 0 {
                "-".to_owned()
            } else {
                #[allow(clippy::cast_precision_loss)]
                let pct = (s.mem_used_bytes as f32 / s.mem_total_bytes as f32) * 100.0;
                format!(
                    "{}/{} ({pct:.0}%)",
                    format_mem_bytes(s.mem_used_bytes, config.base_10_sizes),
                    format_mem_bytes(s.mem_total_bytes, config.base_10_sizes)
                )
            }
        },
    );
    let graph_rect = draw_sub_pane_frame(
        grid,
        rect,
        "Memory",
        &summary,
        theme.mem_box,
        config.rounded_corners,
        theme,
    );
    let cols = graph_sub_columns(graph_rect.width, config.graph_symbol);
    let buckets = build_timeline_buckets(history, interval_ms, window_end_ms, cols, |s| {
        if s.mem_total_bytes == 0 {
            None
        } else {
            #[allow(clippy::cast_precision_loss)]
            Some(((s.mem_used_bytes as f32 / s.mem_total_bytes as f32) * 100.0).clamp(0.0, 100.0))
        }
    });
    draw_gapped_graph_with_gradient(
        grid,
        graph_rect,
        &buckets,
        config.graph_symbol,
        theme.used_stops(),
        theme,
    );
}

#[allow(clippy::too_many_lines)]
fn render_disk_detail_pane(
    grid: &mut Grid,
    rect: Rect,
    history: &[NodeSample],
    interval_ms: u64,
    window_end_ms: u64,
    config: &Config,
    theme: &ThemePalette,
) {
    let has_io = history
        .iter()
        .any(|s| matches!(s.disk_io, DataState::Available(_) | DataState::Stale { .. }));
    let latest_pct = history.last().and_then(|s| match s.disk_max_used_pct {
        DataState::Available(v) | DataState::Stale { value: v, .. } => Some(v),
        _ => None,
    });

    if has_io {
        let peak_bps = history
            .iter()
            .filter_map(|s| match s.disk_io {
                DataState::Available(io) | DataState::Stale { value: io, .. } => {
                    Some(io.read_bytes_per_sec.saturating_add(io.write_bytes_per_sec))
                }
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .max(1024 * 1024); // 1 MiB/s floor so idle I/O stays quiet.

        let latest_io = history.last().and_then(|s| match s.disk_io {
            DataState::Available(io) | DataState::Stale { value: io, .. } => Some(io),
            _ => None,
        });
        let mut summary = String::new();
        if let Some(p) = latest_pct {
            let _ = write!(summary, "max {p:.0}%");
        }
        if let Some(io) = latest_io {
            if !summary.is_empty() {
                summary.push(' ');
            }
            let _ = write!(
                summary,
                "R {} W {}",
                format_rate_bytes_per_sec(io.read_bytes_per_sec, config.base_10_sizes),
                format_rate_bytes_per_sec(io.write_bytes_per_sec, config.base_10_sizes)
            );
        }

        let graph_rect = draw_sub_pane_frame(
            grid,
            rect,
            "Disk I/O",
            &summary,
            theme.mem_box,
            config.rounded_corners,
            theme,
        );
        let cols = graph_sub_columns(graph_rect.width, config.graph_symbol);
        let buckets =
            build_timeline_buckets(history, interval_ms, window_end_ms, cols, |s| {
                match s.disk_io {
                    DataState::Available(io) | DataState::Stale { value: io, .. } => {
                        let total = io.read_bytes_per_sec.saturating_add(io.write_bytes_per_sec);
                        #[allow(clippy::cast_precision_loss)]
                        Some(((total as f32 / peak_bps as f32) * 100.0).clamp(0.0, 100.0))
                    }
                    _ => None,
                }
            });
        draw_gapped_graph_with_gradient(
            grid,
            graph_rect,
            &buckets,
            config.graph_symbol,
            theme.available_stops(),
            theme,
        );
    } else {
        // Fallback when disk I/O is DataState::Unavailable (for example macOS v1):
        // graph worst-volume fullness % and show explicit `I/O n/a` indicator.
        let summary = latest_pct.map_or_else(
            || "I/O n/a".to_owned(),
            |p| format!("max {p:.0}% · I/O n/a"),
        );
        let graph_rect = draw_sub_pane_frame(
            grid,
            rect,
            "Disk",
            &summary,
            theme.mem_box,
            config.rounded_corners,
            theme,
        );
        let cols = graph_sub_columns(graph_rect.width, config.graph_symbol);
        let buckets =
            build_timeline_buckets(history, interval_ms, window_end_ms, cols, |s| {
                match s.disk_max_used_pct {
                    DataState::Available(p) | DataState::Stale { value: p, .. } => {
                        Some(p.clamp(0.0, 100.0))
                    }
                    _ => None,
                }
            });
        draw_gapped_graph_with_gradient(
            grid,
            graph_rect,
            &buckets,
            config.graph_symbol,
            theme.cached_stops(),
            theme,
        );
    }
}

fn render_net_detail_pane(
    grid: &mut Grid,
    rect: Rect,
    history: &[NodeSample],
    interval_ms: u64,
    window_end_ms: u64,
    config: &Config,
    theme: &ThemePalette,
) {
    let peak_bps = history
        .iter()
        .filter_map(|s| match s.net_io {
            DataState::Available(net) | DataState::Stale { value: net, .. } => {
                Some(net.rx_bytes_per_sec.saturating_add(net.tx_bytes_per_sec))
            }
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .max(64 * 1024); // 64 KiB/s floor

    let summary = history
        .last()
        .and_then(|s| match s.net_io {
            DataState::Available(net) | DataState::Stale { value: net, .. } => Some(format!(
                "▼{} ▲{}",
                format_rate_bytes_per_sec(net.rx_bytes_per_sec, config.base_10_sizes),
                format_rate_bytes_per_sec(net.tx_bytes_per_sec, config.base_10_sizes)
            )),
            DataState::WarmingUp => Some("warming up".to_owned()),
            _ => None,
        })
        .unwrap_or_else(|| "-".to_owned());

    let graph_rect = draw_sub_pane_frame(
        grid,
        rect,
        "Network",
        &summary,
        theme.net_box,
        config.rounded_corners,
        theme,
    );
    let cols = graph_sub_columns(graph_rect.width, config.graph_symbol);
    let buckets = build_timeline_buckets(history, interval_ms, window_end_ms, cols, |s| {
        match s.net_io {
            DataState::Available(net) | DataState::Stale { value: net, .. } => {
                let total = net.rx_bytes_per_sec.saturating_add(net.tx_bytes_per_sec);
                #[allow(clippy::cast_precision_loss)]
                Some(((total as f32 / peak_bps as f32) * 100.0).clamp(0.0, 100.0))
            }
            _ => None,
        }
    });
    draw_gapped_graph_with_gradient(
        grid,
        graph_rect,
        &buckets,
        config.graph_symbol,
        theme.download_stops(),
        theme,
    );
}

fn draw_sub_pane_frame(
    grid: &mut Grid,
    rect: Rect,
    title: &str,
    summary: &str,
    border_fg: Color,
    rounded: bool,
    theme: &ThemePalette,
) -> Rect {
    if rect.width < 6 || rect.height < 3 {
        return Rect::default();
    }
    draw_box(
        grid,
        rect,
        title,
        border_fg,
        theme.title,
        theme.main_bg,
        rounded,
    );
    let max_x = rect.x.saturating_add(rect.width.saturating_sub(1));
    let title_end = rect
        .x
        .saturating_add(u16::try_from(title.chars().count() + 4).unwrap_or(10));
    if !summary.is_empty() && max_x > title_end.saturating_add(4) {
        let avail = max_x.saturating_sub(title_end.saturating_add(2));
        let clipped = truncate_label(summary, usize::from(avail.saturating_sub(2)));
        let tag_w = u16::try_from(clipped.chars().count() + 2).unwrap_or(0);
        if tag_w > 2 && max_x > title_end.saturating_add(tag_w) {
            let _ = draw_border_tag(
                grid,
                max_x.saturating_sub(tag_w + 1),
                rect.y,
                max_x.saturating_sub(1),
                None,
                &clipped,
                border_fg,
                theme.graph_text,
                theme.hi_fg,
                theme.main_bg,
            );
        }
    }
    Rect {
        x: rect.x.saturating_add(1),
        y: rect.y.saturating_add(1),
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    }
}

const fn graph_sub_columns(width: u16, symbol: GraphSymbol) -> usize {
    match symbol {
        GraphSymbol::Braille => (width as usize) * 2,
        GraphSymbol::Block | GraphSymbol::Tty => width as usize,
    }
}

/// Maps chronological [`NodeSample`] readings onto `bucket_count` evenly spaced time buckets
/// covering `[window_end_ms - 10m ..= window_end_ms]`.
///
/// Any bucket falling inside a sleep/offline gap (`delta > 3 * interval_ms` between consecutive
/// samples), before the first sample, after the last sample (when stale/offline), or where
/// `extract` returns `None` (`WarmingUp` / `Unavailable`) stays `None` so the graph renders a
/// clean blank gap instead of interpolating across missing time.
pub fn build_timeline_buckets<F>(
    history: &[NodeSample],
    interval_ms: u64,
    window_end_ms: u64,
    bucket_count: usize,
    mut extract: F,
) -> Vec<Option<f32>>
where
    F: FnMut(&NodeSample) -> Option<f32>,
{
    if bucket_count == 0 {
        return Vec::new();
    }
    let mut buckets: Vec<Option<f32>> = vec![None; bucket_count];
    if history.is_empty() {
        return buckets;
    }

    let window_ms = DETAIL_WINDOW_MS;
    let window_start_ms = window_end_ms.saturating_sub(window_ms);
    let gap_threshold_ms = interval_ms.saturating_mul(3);

    // Collect valid (timestamp_ms, value) pairs inside or immediately bounding the window.
    let mut points: Vec<(u64, Option<f32>)> = Vec::with_capacity(history.len());
    for s in history {
        if s.timestamp_ms <= window_end_ms {
            points.push((s.timestamp_ms, extract(s)));
        }
    }
    if points.is_empty() {
        return buckets;
    }

    let ts_to_bucket = |ts: u64| -> usize {
        if ts <= window_start_ms {
            return 0;
        }
        if ts >= window_end_ms {
            return bucket_count - 1;
        }
        let rel = u128::from(ts - window_start_ms);
        let span = u128::from(window_ms.max(1));
        let last_bucket = u128::try_from(bucket_count - 1).unwrap_or(0);
        let idx = (rel * last_bucket + (span / 2)) / span;
        usize::try_from(idx)
            .unwrap_or(bucket_count - 1)
            .min(bucket_count - 1)
    };

    for i in 0..points.len() {
        let (ts, val_opt) = points[i];
        if ts < window_start_ms {
            continue;
        }
        let b = ts_to_bucket(ts);
        if let Some(val) = val_opt {
            buckets[b] = Some(match buckets[b] {
                Some(prev) => prev.max(val),
                None => val,
            });
        }

        // Fill contiguous intermediate buckets ONLY when consecutive samples are within
        // `<= 3 * interval_ms` (never bridging across a sleep/offline gap or `None` sample).
        if i > 0 {
            let (prev_ts, prev_val_opt) = points[i - 1];
            let delta = ts.saturating_sub(prev_ts);
            if delta > 0
                && delta <= gap_threshold_ms
                && let (Some(prev_val), Some(cur_val)) = (prev_val_opt, val_opt)
            {
                let b0 = ts_to_bucket(prev_ts.max(window_start_ms));
                if b > b0 + 1 {
                    let steps = b - b0;
                    for step in 1..steps {
                        #[allow(clippy::cast_precision_loss)]
                        let t = step as f32 / steps as f32;
                        let interp = prev_val + (cur_val - prev_val) * t;
                        buckets[b0 + step] = Some(interp);
                    }
                }
            }
        }
    }

    buckets
}

fn render_cpu_sparkline(history: &[NodeSample], width: usize) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if width == 0 || history.is_empty() {
        return String::new();
    }
    let start = history.len().saturating_sub(width);
    let slice = &history[start..];
    let mut out = String::with_capacity(width * 3);
    for _ in 0..width.saturating_sub(slice.len()) {
        out.push(' ');
    }
    for s in slice {
        match s.cpu_busy_pct {
            DataState::Available(v) | DataState::Stale { value: v, .. } => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let idx = ((v.clamp(0.0, 100.0) / 100.0) * 7.0).round() as usize;
                out.push(BARS[idx.min(7)]);
            }
            _ => out.push(' '),
        }
    }
    out
}

fn detail_meta_tag(info: &FleetNodeSnapshot, tz_offset_secs: i32) -> String {
    let os_arch = format_os_arch(info.os.as_deref(), info.arch.as_deref());
    let mut out = String::new();
    if os_arch != "-" {
        out.push_str(&os_arch);
    }
    if let Some(ref ver) = info.agent_version {
        if !out.is_empty() {
            out.push_str(" · ");
        }
        let _ = write!(out, "v{ver}");
    }
    if let Some(interval_ms) = info.interval_ms {
        if !out.is_empty() {
            out.push_str(" · ");
        }
        let _ = write!(out, "{}s", (interval_ms / 1000).max(1));
    }
    if info.status == NodeStatus::Offline
        && let Some(seen) = info.last_seen_ms
    {
        if !out.is_empty() {
            out.push_str(" · ");
        }
        let _ = write!(out, "last {}", format_hhmmss(seen, tz_offset_secs));
    } else if info.status == NodeStatus::Stale
        && let Some(age) = info.sample_age_ms
    {
        if !out.is_empty() {
            out.push_str(" · ");
        }
        let _ = write!(out, "age {}", format_age_ms(age));
    }
    if out.is_empty() {
        "pending".to_owned()
    } else {
        out
    }
}

fn format_os_arch(os: Option<&str>, arch: Option<&str>) -> String {
    let os_short = match os {
        Some("windows") => "win",
        Some("linux") => "linux",
        Some("macos") => "mac",
        Some(other) if !other.is_empty() => other,
        _ => return "-".to_owned(),
    };
    let arch_short = match arch {
        Some("x86_64") => "x64",
        Some("aarch64") => "arm64",
        Some(other) if !other.is_empty() => other,
        _ => return os_short.to_owned(),
    };
    format!("{os_short}/{arch_short}")
}

fn format_compact_bytes(bytes: u64, base_10: bool) -> String {
    let step = if base_10 { 1000.0 } else { 1024.0 };
    #[allow(clippy::cast_precision_loss)]
    let mut val = bytes as f64;
    let units = ["B", "K", "M", "G", "T"];
    let mut idx = 0usize;
    while val >= step && idx + 1 < units.len() {
        val /= step;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes}B")
    } else if val >= 100.0 {
        format!("{val:.0}{}", units[idx])
    } else {
        format!("{val:.1}{}", units[idx])
    }
}

fn format_compact_rate(bps: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mut val = bps as f64;
    let units = ["B", "K", "M", "G"];
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < units.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bps}B")
    } else if val >= 100.0 {
        format!("{val:.0}{}", units[idx])
    } else {
        format!("{val:.1}{}", units[idx])
    }
}

fn format_short_uptime(secs: u64) -> String {
    if secs >= 86_400 {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        format!("{days}d {hours:02}h")
    } else {
        format_uptime(secs)
    }
}

fn format_age_ms(age_ms: u64) -> String {
    let secs = age_ms / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn format_hhmmss(unix_ms: u64, tz_offset_secs: i32) -> String {
    let base_secs = i64::try_from(unix_ms / 1000).unwrap_or(0);
    let shifted = base_secs.saturating_add(i64::from(tz_offset_secs));
    let secs_of_day = u32::try_from(shifted.rem_euclid(86_400)).unwrap_or(0);
    let h = secs_of_day / 3600;
    let m = (secs_of_day % 3600) / 60;
    let s = secs_of_day % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn format_hhmm(unix_ms: u64, tz_offset_secs: i32) -> String {
    let base_secs = i64::try_from(unix_ms / 1000).unwrap_or(0);
    let shifted = base_secs.saturating_add(i64::from(tz_offset_secs));
    let secs_of_day = u32::try_from(shifted.rem_euclid(86_400)).unwrap_or(0);
    let h = secs_of_day / 3600;
    let m = (secs_of_day % 3600) / 60;
    format!("{h:02}:{m:02}")
}

fn draw_box(
    grid: &mut Grid,
    rect: Rect,
    title: &str,
    border_fg: Color,
    title_fg: Color,
    bg: Color,
    rounded: bool,
) {
    draw_box_frame(grid, rect, border_fg, bg, rounded);
    if !title.is_empty() && rect.width > 5 {
        let max_x = rect.x.saturating_add(rect.width.saturating_sub(1));
        let _ = draw_border_tag(
            grid,
            rect.x.saturating_add(2),
            rect.y,
            max_x,
            None,
            title,
            border_fg,
            title_fg,
            title_fg,
            bg,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    grid: &mut Grid,
    x: u16,
    y: u16,
    max_width: u16,
    text: &str,
    fg: Color,
    bg: Color,
    bold: bool,
) {
    if max_width == 0 {
        return;
    }
    let clipped: String = text.chars().take(usize::from(max_width)).collect();
    grid.write_str(x, y, &clipped, fg, bg, bold);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_right(
    grid: &mut Grid,
    x: u16,
    y: u16,
    width: u16,
    text: &str,
    fg: Color,
    bg: Color,
    bold: bool,
) {
    if width == 0 {
        return;
    }
    let clipped: String = text.chars().take(usize::from(width)).collect();
    let len = u16::try_from(clipped.chars().count()).unwrap_or(width);
    let start_x = x.saturating_add(width.saturating_sub(len));
    grid.write_str(start_x, y, &clipped, fg, bg, bold);
}

fn truncate_label(raw: &str, max_chars: usize) -> String {
    let clean: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    if max_chars == 0 {
        return String::new();
    }
    let count = clean.chars().count();
    if count <= max_chars {
        return clean;
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = clean.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use btop_model::{DiskIoRate, NetIoRate};

    use super::*;

    fn sample(ts: u64, cpu: Option<f32>) -> NodeSample {
        NodeSample {
            timestamp_ms: ts,
            cpu_busy_pct: match cpu {
                Some(v) => DataState::Available(v),
                None => DataState::WarmingUp,
            },
            mem_used_bytes: 16 * 1024 * 1024 * 1024,
            mem_total_bytes: 32 * 1024 * 1024 * 1024,
            disk_max_used_pct: DataState::Available(60.0),
            disk_io: DataState::Available(DiskIoRate {
                read_bytes_per_sec: 512 * 1024,
                write_bytes_per_sec: 256 * 1024,
            }),
            net_io: DataState::Available(NetIoRate {
                rx_bytes_per_sec: 1024 * 1024,
                tx_bytes_per_sec: 128 * 1024,
            }),
            uptime_secs: 3600,
        }
    }

    #[test]
    fn timeline_buckets_leave_clean_blank_gaps_across_sleep_spans() {
        let base = 1_000_000_000u64;
        // 0..120s online, 120s..420s sleep gap (300s >> 15s threshold), 420s..600s online.
        let mut history = Vec::new();
        for step in 0..=24 {
            history.push(sample(base + step * 5_000, Some(40.0)));
        }
        for step in 84..=120 {
            history.push(sample(base + step * 5_000, Some(60.0)));
        }

        let buckets = build_timeline_buckets(&history, 5_000, base + 600_000, 60, |s| {
            match s.cpu_busy_pct {
                DataState::Available(v) => Some(v),
                _ => None,
            }
        });
        assert_eq!(buckets.len(), 60);
        // Active regions have values.
        assert!(buckets[5].is_some());
        assert!(buckets[55].is_some());
        // Middle sleep gap (~buckets 15..38) MUST be None (never interpolated!).
        for (idx, b) in buckets.iter().enumerate().take(38).skip(15) {
            assert!(
                b.is_none(),
                "expected blank sleep gap at bucket {idx}, got {b:?}"
            );
        }

        // Samples strictly older than the 10-minute window must age off completely (all None)
        // instead of remaining pinned in bucket 0.
        let expired_window_end = base + 600_000 + DETAIL_WINDOW_MS + 5_000;
        let expired_buckets =
            build_timeline_buckets(&history, 5_000, expired_window_end, 60, |s| {
                match s.cpu_busy_pct {
                    DataState::Available(v) => Some(v),
                    _ => None,
                }
            });
        assert!(
            expired_buckets.iter().all(Option::is_none),
            "expired samples older than 10m must age off completely from the detail graph"
        );
    }

    #[test]
    fn ultra_compact_40x12_table_stays_strictly_within_borders() {
        let snap = FleetViewSnapshot {
            captured_at_ms: 1_795_375_845_000,
            nodes: vec![FleetViewNode {
                info: FleetNodeSnapshot {
                    name: "air".to_owned(),
                    host: "air".to_owned(),
                    port: 9127,
                    status: NodeStatus::Stale,
                    compatibility: DataState::Available(1),
                    schema_version: Some(1),
                    agent_version: Some("0.3.0".to_owned()),
                    os: Some("macos".to_owned()),
                    arch: Some("aarch64".to_owned()),
                    interval_ms: Some(5_000),
                    sample_age_ms: Some(28_000),
                    last_seen_ms: Some(1_795_375_817_000),
                    last_error: Some("timed out".to_owned()),
                    sample_count: 1,
                    latest: Some(sample(1_795_375_817_000, Some(22.0))),
                },
                history: vec![sample(1_795_375_817_000, Some(22.0))],
            }],
        };
        let grid = render_fleet_frame(
            &snap,
            &FleetViewState::default(),
            &Config::default(),
            Size {
                width: 40,
                height: 12,
            },
        );
        let text = grid.to_plain_text();
        assert!(
            text.contains("stale 28s"),
            "40-col compact table must keep stale age visible inside borders:\n{text}"
        );
        for line in text.lines() {
            assert_eq!(
                line.chars().count(),
                40,
                "row width must stay exactly 40 chars: {line:?}"
            );
        }

        // Exhaustive check: across EVERY supported terminal width 40..=200, allocated columns
        // never exceed `inner_w` and right borders remain intact.
        for width in 40..=200u16 {
            let inner_w = width - 2;
            let cols = TableColumns::for_width(inner_w);
            assert!(
                cols.total_allocated_width() <= inner_w,
                "width {width} (inner {inner_w}) allocated {} > {inner_w}",
                cols.total_allocated_width()
            );
            let frame = render_fleet_frame(
                &snap,
                &FleetViewState::default(),
                &Config::default(),
                Size { width, height: 18 },
            );
            let row = frame.to_plain_text();
            let data_line = row.lines().nth(2).expect("node row");
            assert!(
                data_line.ends_with('│'),
                "width {width} overwrote right table border: {data_line:?}"
            );
            assert!(
                data_line.contains("stale 28s"),
                "width {width} clipped stale age: {data_line:?}"
            );
        }
    }
}
