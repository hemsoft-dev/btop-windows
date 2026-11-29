//! Permanently read-only interactive `Fleet View` TUI loop (standalone `fleet` subcommand and
//! `Tab`-toggled view inside the local TUI).
//!
//! By design (ADR-0004, `AGENTS.md` §3), Fleet View exposes zero process-termination, service-control,
//! priority, or remote-command actions.

use std::time::{Duration, Instant};

use btop_config::{Config, ThemeSearchPaths};
use btop_fleet::{FleetNodeConfig, FleetPoller, FleetPollerConfig};
use btop_model::FleetViewSnapshot;
use btop_term::{
    DiffEncoder, Grid, HitAction, InputSource, KeyCode, KeyEvent, MouseButton, MouseEvent,
    MouseKind, Size, TermEvent, TerminalGuard, with_term_signals_masked,
};
use btop_ui::theme::ThemePalette;
use btop_ui::{FleetViewState, fleet_visible_rows, render_fleet_frame};

use crate::{AppError, ConfigOverrides};

const DEFAULT_FLEET_TUI_SIZE: Size = Size {
    width: 120,
    height: 40,
};
const CLOCK_TICK_INTERVAL: Duration = Duration::from_secs(1);
const FULL_REDRAW_INTERVAL: Duration = Duration::from_secs(5);

/// Exit reason returned by [`run_embedded_fleet_view`] when toggled from the local TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleetViewExit {
    ReturnToLocal,
    QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FleetLoopAction {
    None,
    Redraw,
    ReturnToLocal,
    Quit,
}

/// Runs standalone `btop fleet` / `btop-fleet fleet` interactive `Fleet View`.
pub fn run_fleet_tui_loop(
    targets: Vec<FleetNodeConfig>,
    input: &mut dyn InputSource,
    config: &Config,
    overrides: &ConfigOverrides,
) -> Result<u64, AppError> {
    let mut guard = TerminalGuard::enter()?;
    let mut size = guard.size().unwrap_or(DEFAULT_FLEET_TUI_SIZE);
    let result = run_fleet_view_on_guard(
        &mut guard, input, targets, config, overrides, &mut size, false,
    );
    drop(guard);
    result.map(|(frames, _)| frames)
}

/// Runs embedded `Fleet View` on an existing [`TerminalGuard`] when toggled from local TUI via `Tab`.
pub fn run_embedded_fleet_view(
    guard: &mut TerminalGuard,
    input: &mut dyn InputSource,
    targets: Vec<FleetNodeConfig>,
    config: &Config,
    overrides: &ConfigOverrides,
    size: &mut Size,
) -> Result<(u64, FleetViewExit), AppError> {
    run_fleet_view_on_guard(guard, input, targets, config, overrides, size, true)
}

fn run_fleet_view_on_guard(
    guard: &mut TerminalGuard,
    input: &mut dyn InputSource,
    targets: Vec<FleetNodeConfig>,
    config: &Config,
    overrides: &ConfigOverrides,
    size: &mut Size,
    can_toggle_local: bool,
) -> Result<(u64, FleetViewExit), AppError> {
    let poller =
        with_term_signals_masked(|| FleetPoller::start(targets, FleetPollerConfig::default()));

    let mut state = build_fleet_ui_state(config, overrides, can_toggle_local);
    let mut last_gen = poller.generation();
    let mut snapshot = poller.snapshot();
    let mut prev_grid: Option<Grid> = None;
    let mut last_clock_tick = Instant::now();
    let mut last_full_redraw = Instant::now();
    let mut dirty = true;
    let mut frames_rendered = 0u64;
    let mut exit_reason = FleetViewExit::QuitApp;

    let run_result: Result<(), AppError> = (|| {
        loop {
            let gen_now = poller.generation();
            if gen_now != last_gen || last_clock_tick.elapsed() >= CLOCK_TICK_INTERVAL {
                last_gen = gen_now;
                last_clock_tick = Instant::now();
                state.tz_offset_secs = btop_sys::local_utc_offset_secs();
                snapshot = poller.snapshot();
                dirty = true;
            }

            let visible_rows = fleet_visible_rows(*size, snapshot.nodes.len());
            state.clamp(snapshot.nodes.len(), visible_rows);

            if last_full_redraw.elapsed() >= FULL_REDRAW_INTERVAL {
                prev_grid = None;
                dirty = true;
            }

            if dirty {
                let is_full = prev_grid.is_none();
                let encoder = DiffEncoder {
                    sync_output: config.terminal_sync,
                };
                let next_grid = render_fleet_frame(&snapshot, &state, config, *size);
                let payload = encoder.encode(prev_grid.as_ref(), &next_grid);
                guard.write_frame(&payload)?;
                if is_full {
                    last_full_redraw = Instant::now();
                }
                prev_grid = Some(next_grid);
                frames_rendered += 1;
                dirty = false;
            }

            match input.poll(Duration::from_millis(50))? {
                Some(event) => {
                    match handle_fleet_event(
                        event,
                        guard,
                        &snapshot,
                        size,
                        config,
                        &mut state,
                        visible_rows,
                        &mut prev_grid,
                    ) {
                        FleetLoopAction::None => {}
                        FleetLoopAction::Redraw => dirty = true,
                        FleetLoopAction::ReturnToLocal => {
                            exit_reason = FleetViewExit::ReturnToLocal;
                            break;
                        }
                        FleetLoopAction::Quit => {
                            exit_reason = FleetViewExit::QuitApp;
                            break;
                        }
                    }
                }
                None => {
                    if let Ok(live) = guard.size()
                        && live != *size
                    {
                        *size = live;
                        prev_grid = None;
                        dirty = true;
                    }
                }
            }
        }
        Ok(())
    })();

    poller.stop();
    run_result?;
    Ok((frames_rendered, exit_reason))
}

fn build_fleet_ui_state(
    config: &Config,
    overrides: &ConfigOverrides,
    can_toggle_local: bool,
) -> FleetViewState {
    let search = ThemeSearchPaths::resolve(overrides.themes_dir.as_deref());
    let resolved_theme = Some(ThemePalette::resolve(
        &config.color_theme,
        config.theme_background,
        &search,
    ));
    FleetViewState {
        selected: 0,
        scroll_offset: 0,
        tz_offset_secs: btop_sys::local_utc_offset_secs(),
        can_toggle_local,
        resolved_theme,
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_fleet_event(
    event: TermEvent,
    guard: &TerminalGuard,
    snapshot: &FleetViewSnapshot,
    size: &mut Size,
    config: &Config,
    state: &mut FleetViewState,
    visible_rows: usize,
    prev_grid: &mut Option<Grid>,
) -> FleetLoopAction {
    match event {
        TermEvent::FocusGained => {
            *prev_grid = None;
            FleetLoopAction::Redraw
        }
        TermEvent::Resize(new_size) => {
            *size = guard.size().unwrap_or(new_size);
            *prev_grid = None;
            FleetLoopAction::Redraw
        }
        TermEvent::Key(k) => {
            handle_fleet_key(k, snapshot.nodes.len(), state, visible_rows, prev_grid)
        }
        TermEvent::Mouse(mouse) => {
            if config.disable_mouse {
                return FleetLoopAction::None;
            }
            handle_fleet_mouse(
                mouse,
                snapshot.nodes.len(),
                state,
                visible_rows,
                prev_grid.as_ref(),
            )
        }
    }
}

fn handle_fleet_key(
    key: KeyEvent,
    node_count: usize,
    state: &mut FleetViewState,
    visible_rows: usize,
    prev_grid: &mut Option<Grid>,
) -> FleetLoopAction {
    if key.is_ctrl_c() {
        return FleetLoopAction::Quit;
    }
    if key.ctrl && !key.alt && matches!(key.code, KeyCode::Char('l' | 'L')) {
        *prev_grid = None;
        return FleetLoopAction::Redraw;
    }
    if key.ctrl || key.alt {
        return FleetLoopAction::None;
    }
    match key.code {
        KeyCode::Char('q') => FleetLoopAction::Quit,
        KeyCode::Tab | KeyCode::Esc if state.can_toggle_local => FleetLoopAction::ReturnToLocal,
        KeyCode::Up | KeyCode::Char('k') => {
            state.move_up(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        KeyCode::Down | KeyCode::Char('j') => {
            state.move_down(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        KeyCode::PageUp => {
            state.page_up(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        KeyCode::PageDown => {
            state.page_down(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        KeyCode::Home | KeyCode::Char('g') => {
            state.home(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        KeyCode::End | KeyCode::Char('G') => {
            state.end(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        _ => FleetLoopAction::None,
    }
}

fn handle_fleet_mouse(
    mouse: MouseEvent,
    node_count: usize,
    state: &mut FleetViewState,
    visible_rows: usize,
    prev_grid: Option<&Grid>,
) -> FleetLoopAction {
    match mouse.kind {
        MouseKind::ScrollUp => {
            state.move_up(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        MouseKind::ScrollDown => {
            state.move_down(node_count, visible_rows);
            FleetLoopAction::Redraw
        }
        MouseKind::Down(MouseButton::Left) => {
            let hit = prev_grid
                .and_then(|g| g.hit_map.hit_test(mouse.col, mouse.row))
                .cloned();
            match hit {
                Some(HitAction::SelectFleetNode(idx)) => {
                    state.select(idx, node_count, visible_rows);
                    FleetLoopAction::Redraw
                }
                Some(HitAction::ToggleFleetView) if state.can_toggle_local => {
                    FleetLoopAction::ReturnToLocal
                }
                _ => FleetLoopAction::None,
            }
        }
        _ => FleetLoopAction::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    #[test]
    fn fleet_key_handler_is_strictly_read_only_and_supports_navigation_and_toggle() {
        let mut state = FleetViewState {
            can_toggle_local: true,
            ..FleetViewState::default()
        };
        let mut prev_grid = None;

        // Navigation keys work.
        assert_eq!(
            handle_fleet_key(plain_key(KeyCode::Down), 4, &mut state, 4, &mut prev_grid),
            FleetLoopAction::Redraw
        );
        assert_eq!(state.selected, 1);

        assert_eq!(
            handle_fleet_key(
                plain_key(KeyCode::Char('G')),
                4,
                &mut state,
                4,
                &mut prev_grid
            ),
            FleetLoopAction::Redraw
        );
        assert_eq!(state.selected, 3);

        // Local process/service action keys (`t`, `K`, `N`, `s`, `x`, `S`) MUST be no-ops.
        for forbidden in ['t', 'K', 'N', 's', 'x', 'S'] {
            assert_eq!(
                handle_fleet_key(
                    plain_key(KeyCode::Char(forbidden)),
                    4,
                    &mut state,
                    4,
                    &mut prev_grid
                ),
                FleetLoopAction::None,
                "key '{forbidden}' must be a no-op in permanently read-only Fleet View"
            );
        }

        // Tab returns to local view when embedded.
        assert_eq!(
            handle_fleet_key(plain_key(KeyCode::Tab), 4, &mut state, 4, &mut prev_grid),
            FleetLoopAction::ReturnToLocal
        );

        // Standalone Fleet View ignores Tab and quits on q / Ctrl+C.
        state.can_toggle_local = false;
        assert_eq!(
            handle_fleet_key(plain_key(KeyCode::Tab), 4, &mut state, 4, &mut prev_grid),
            FleetLoopAction::None
        );
        assert_eq!(
            handle_fleet_key(
                plain_key(KeyCode::Char('q')),
                4,
                &mut state,
                4,
                &mut prev_grid
            ),
            FleetLoopAction::Quit
        );
    }
}
