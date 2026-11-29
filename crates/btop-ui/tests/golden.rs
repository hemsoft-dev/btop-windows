use std::path::Path;

use btop_config::{Config, GraphSymbol};
use btop_model::parse_jsonl_file;
use btop_term::Size;
use btop_ui::UiHistory;

fn fixture_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn render_fixture_with_config(fixture: &str, config: &Config, width: u16, height: u16) -> String {
    let snapshots = parse_jsonl_file(&fixture_path(fixture)).expect("load fixture");
    let mut history = UiHistory::default();
    // Seed multiple wave cycles so Braille and Block graphs show rich deterministic shapes.
    for _ in 0..8 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    btop_ui::render_with_history(latest, &history, config, Size { width, height }).to_plain_text()
}

fn cpu_only_config(symbol: GraphSymbol) -> Config {
    Config {
        graph_symbol: symbol,
        shown_boxes: "cpu".to_owned(),
        ..Config::default()
    }
}

#[test]
fn golden_cpu_braille_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &cpu_only_config(GraphSymbol::Braille),
        80,
        24,
    );
    insta::assert_snapshot!("cpu_braille_80x24", rendered);
}

#[test]
fn golden_cpu_braille_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &cpu_only_config(GraphSymbol::Braille),
        120,
        40,
    );
    insta::assert_snapshot!("cpu_braille_120x40", rendered);
}

#[test]
fn golden_cpu_braille_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &cpu_only_config(GraphSymbol::Braille),
        200,
        60,
    );
    insta::assert_snapshot!("cpu_braille_200x60", rendered);
}

#[test]
fn golden_cpu_block_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &cpu_only_config(GraphSymbol::Block),
        80,
        24,
    );
    insta::assert_snapshot!("cpu_block_80x24", rendered);
}

#[test]
fn golden_cpu_block_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &cpu_only_config(GraphSymbol::Block),
        120,
        40,
    );
    insta::assert_snapshot!("cpu_block_120x40", rendered);
}

#[test]
fn golden_cpu_block_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &cpu_only_config(GraphSymbol::Block),
        200,
        60,
    );
    insta::assert_snapshot!("cpu_block_200x60", rendered);
}

#[test]
fn golden_proc_panel_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &Config::default(),
        80,
        24,
    );
    insta::assert_snapshot!("proc_panel_80x24", rendered);
}

#[test]
fn golden_proc_panel_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &Config::default(),
        120,
        40,
    );
    insta::assert_snapshot!("proc_panel_120x40", rendered);
}

#[test]
fn golden_proc_panel_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &Config::default(),
        200,
        60,
    );
    insta::assert_snapshot!("proc_panel_200x60", rendered);
}

fn mem_only_config(mem_graphs: bool) -> Config {
    Config {
        shown_boxes: "mem".to_owned(),
        mem_graphs,
        show_disks: false,
        ..Config::default()
    }
}

#[test]
fn golden_mem_graph_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &mem_only_config(true),
        80,
        24,
    );
    insta::assert_snapshot!("mem_graph_80x24", rendered);
}

#[test]
fn golden_mem_graph_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &mem_only_config(true),
        120,
        40,
    );
    insta::assert_snapshot!("mem_graph_120x40", rendered);
}

#[test]
fn golden_mem_graph_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &mem_only_config(true),
        200,
        60,
    );
    insta::assert_snapshot!("mem_graph_200x60", rendered);
}

#[test]
fn golden_mem_meter_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &mem_only_config(false),
        80,
        24,
    );
    insta::assert_snapshot!("mem_meter_80x24", rendered);
}

#[test]
fn golden_mem_meter_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &mem_only_config(false),
        120,
        40,
    );
    insta::assert_snapshot!("mem_meter_120x40", rendered);
}

#[test]
fn golden_mem_meter_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &mem_only_config(false),
        200,
        60,
    );
    insta::assert_snapshot!("mem_meter_200x60", rendered);
}

#[test]
fn golden_disks_split_120x40() {
    let cfg = Config {
        shown_boxes: "cpu mem proc".to_owned(),
        show_disks: true,
        io_mode: false,
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 120, 40);
    insta::assert_snapshot!("disks_split_120x40", rendered);
}

#[test]
fn golden_disks_split_200x60() {
    let cfg = Config {
        shown_boxes: "cpu mem proc".to_owned(),
        show_disks: true,
        io_mode: false,
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 200, 60);
    insta::assert_snapshot!("disks_split_200x60", rendered);
}

#[test]
fn golden_disk_io_mode_120x40() {
    let cfg = Config {
        shown_boxes: "cpu mem proc".to_owned(),
        show_disks: true,
        io_mode: true,
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 120, 40);
    insta::assert_snapshot!("disk_io_mode_120x40", rendered);
}

#[test]
fn golden_disk_io_mode_200x60() {
    let cfg = Config {
        shown_boxes: "cpu mem proc".to_owned(),
        show_disks: true,
        io_mode: true,
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 200, 60);
    insta::assert_snapshot!("disk_io_mode_200x60", rendered);
}

fn net_only_config(net_auto: bool) -> Config {
    Config {
        shown_boxes: "net".to_owned(),
        net_auto,
        net_sync: true,
        net_download: 500,
        net_upload: 250,
        ..Config::default()
    }
}

#[test]
fn golden_net_auto_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &net_only_config(true),
        80,
        24,
    );
    insta::assert_snapshot!("net_auto_80x24", rendered);
}

#[test]
fn golden_net_auto_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &net_only_config(true),
        120,
        40,
    );
    insta::assert_snapshot!("net_auto_120x40", rendered);
}

#[test]
fn golden_net_auto_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &net_only_config(true),
        200,
        60,
    );
    insta::assert_snapshot!("net_auto_200x60", rendered);
}

#[test]
fn golden_net_fixed_80x24() {
    let rendered = render_fixture_with_config(
        "win11-8core-single-gpu-desktop.jsonl",
        &net_only_config(false),
        80,
        24,
    );
    insta::assert_snapshot!("net_fixed_80x24", rendered);
}

#[test]
fn golden_net_fixed_120x40() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &net_only_config(false),
        120,
        40,
    );
    insta::assert_snapshot!("net_fixed_120x40", rendered);
}

#[test]
fn golden_net_fixed_200x60() {
    let rendered = render_fixture_with_config(
        "win11-16core-dual-gpu-desktop.jsonl",
        &net_only_config(false),
        200,
        60,
    );
    insta::assert_snapshot!("net_fixed_200x60", rendered);
}

fn render_fixture_preset(fixture: &str, preset: u8, width: u16, height: u16) -> String {
    let snapshots = parse_jsonl_file(&fixture_path(fixture)).expect("load fixture");
    let mut history = UiHistory::default();
    for _ in 0..8 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    let config = Config::default();
    let mut state = btop_ui::UiState::from_config(&config);
    assert!(
        state.layout.apply_preset(preset),
        "preset {preset} should exist in default config"
    );
    btop_ui::render_frame(latest, &history, &state, &config, Size { width, height }).to_plain_text()
}

#[test]
fn golden_preset_0_120x40() {
    let rendered = render_fixture_preset("win11-16core-dual-gpu-desktop.jsonl", 0, 120, 40);
    insta::assert_snapshot!("preset_0_120x40", rendered);
}

#[test]
fn golden_preset_1_120x40() {
    let rendered = render_fixture_preset("win11-16core-dual-gpu-desktop.jsonl", 1, 120, 40);
    insta::assert_snapshot!("preset_1_120x40", rendered);
}

#[test]
fn golden_preset_2_120x40() {
    let rendered = render_fixture_preset("win11-16core-dual-gpu-desktop.jsonl", 2, 120, 40);
    insta::assert_snapshot!("preset_2_120x40", rendered);
}

#[test]
fn golden_size_error_40x12() {
    let rendered = render_fixture_preset("win11-8core-single-gpu-desktop.jsonl", 0, 40, 12);
    insta::assert_snapshot!("size_error_40x12", rendered);
}

fn render_proc_mode(
    configure: impl FnOnce(&mut btop_ui::UiState, &btop_model::Snapshot, &UiHistory),
) -> String {
    let snapshots =
        parse_jsonl_file(&fixture_path("win11-16core-dual-gpu-desktop.jsonl")).expect("fixture");
    let mut history = UiHistory::default();
    for _ in 0..4 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    let config = Config {
        shown_boxes: "proc".to_owned(),
        ..Config::default()
    };
    let mut state = btop_ui::UiState::from_config(&config);
    configure(&mut state, latest, &history);
    btop_ui::render_frame(
        latest,
        &history,
        &state,
        &config,
        Size {
            width: 120,
            height: 40,
        },
    )
    .to_plain_text()
}

#[test]
fn golden_proc_tree_120x40() {
    let rendered = render_proc_mode(|state, _, _| {
        state.proc.tree_mode = true;
        state.proc.aggregate = true;
    });
    insta::assert_snapshot!("proc_tree_120x40", rendered);
}

#[test]
fn golden_proc_regex_filter_120x40() {
    let rendered = render_proc_mode(|state, _, _| {
        state.proc.set_filter("!(code|rust)");
    });
    insta::assert_snapshot!("proc_regex_filter_120x40", rendered);
}

#[test]
fn golden_proc_paused_120x40() {
    let rendered = render_proc_mode(|state, snap, history| {
        if let btop_model::DataState::Available(ref list) = snap.processes {
            state.proc.toggle_pause(Some(list), Some(history));
        }
    });
    insta::assert_snapshot!("proc_paused_120x40", rendered);
}

#[test]
fn golden_proc_followed_120x40() {
    let rendered = render_proc_mode(|state, snap, history| {
        if let btop_model::DataState::Available(ref list) = snap.processes {
            let (rows, _) = btop_ui::build_visible_rows(list, &state.proc);
            state.proc.selected = 1;
            let _ = state.proc.toggle_follow(&rows);
            state.proc.toggle_pause(Some(list), Some(history));
        }
    });
    insta::assert_snapshot!("proc_followed_120x40", rendered);
}

fn render_proc_detail_golden(target_pid: u32) -> String {
    let mut snapshots =
        parse_jsonl_file(&fixture_path("win11-16core-dual-gpu-desktop.jsonl")).expect("fixture");
    // Enrich fixture entries with realistic SystemProcessIdInformation image paths and PPL states
    // so golden snapshots cover both standard and PPL-restricted overlays deterministically.
    for snap in &mut snapshots {
        if let btop_model::DataState::Available(ref mut list) = snap.processes {
            for proc_entry in list {
                match proc_entry.identity.pid {
                    4216 => {
                        proc_entry.image_path = Some(
                            "C:\\Users\\franz\\.rustup\\toolchains\\stable-x86_64-pc-windows-msvc\\bin\\rust-analyzer.exe"
                                .to_owned(),
                        );
                        proc_entry.command_line = Some(
                            "\"C:\\Users\\franz\\.rustup\\toolchains\\stable-x86_64-pc-windows-msvc\\bin\\rust-analyzer.exe\" --log-file C:\\Temp\\ra.log"
                                .to_owned(),
                        );
                    }
                    720 => {
                        proc_entry.image_path = Some("C:\\Windows\\System32\\csrss.exe".to_owned());
                        proc_entry.command_line = None;
                        proc_entry.command_line_denied = true;
                        proc_entry.user = None;
                        proc_entry.user_denied = true;
                        proc_entry.is_protected = true;
                    }
                    _ => {}
                }
            }
        }
    }
    let mut history = UiHistory::default();
    for _ in 0..8 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    let config = Config {
        shown_boxes: "proc".to_owned(),
        ..Config::default()
    };
    let mut state = btop_ui::UiState::from_config(&config);
    if let btop_model::DataState::Available(ref list) = latest.processes {
        let (rows, _) = btop_ui::build_visible_rows(list, &state.proc);
        if let Some(idx) = rows.iter().position(|r| r.entry.identity.pid == target_pid) {
            state.proc.selected = idx;
            let _ = state.proc.toggle_detail_selected(&rows, 20);
        }
    }
    btop_ui::render_frame(
        latest,
        &history,
        &state,
        &config,
        Size {
            width: 120,
            height: 40,
        },
    )
    .to_plain_text()
}

#[test]
fn golden_proc_detail_standard_120x40() {
    let rendered = render_proc_detail_golden(4216);
    insta::assert_snapshot!("proc_detail_standard_120x40", rendered);
}

#[test]
fn golden_proc_detail_ppl_120x40() {
    let rendered = render_proc_detail_golden(720);
    insta::assert_snapshot!("proc_detail_ppl_120x40", rendered);
}

fn render_services_golden(is_elevated: bool) -> String {
    let mut snapshots =
        parse_jsonl_file(&fixture_path("win11-16core-dual-gpu-desktop.jsonl")).expect("fixture");
    let services = vec![
        btop_model::ServiceEntry {
            name: "Spooler".to_owned(),
            display_name: "Print Spooler".to_owned(),
            state: "Start Pending".to_owned(),
            start_type: "Auto".to_owned(),
            pid: Some(4216),
        },
        btop_model::ServiceEntry {
            name: "wuauserv".to_owned(),
            display_name: "Windows Update".to_owned(),
            state: "Stop Pending".to_owned(),
            start_type: "Manual".to_owned(),
            pid: Some(4216),
        },
        btop_model::ServiceEntry {
            name: "W32Time".to_owned(),
            display_name: "Windows Time".to_owned(),
            state: "Running".to_owned(),
            start_type: "Auto".to_owned(),
            pid: Some(720),
        },
        btop_model::ServiceEntry {
            name: "EventLog".to_owned(),
            display_name: "Windows Event Log".to_owned(),
            state: "Running".to_owned(),
            start_type: "Auto".to_owned(),
            pid: Some(720),
        },
        btop_model::ServiceEntry {
            name: "Fax".to_owned(),
            display_name: "Fax".to_owned(),
            state: "Stopped".to_owned(),
            start_type: "Disabled".to_owned(),
            pid: None,
        },
    ];
    for snap in &mut snapshots {
        snap.services = btop_model::DataState::Available(services.clone());
    }
    let mut history = UiHistory::default();
    for _ in 0..8 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    let config = Config {
        shown_boxes: "cpu mem net proc".to_owned(),
        ..Config::default()
    };
    let mut state = btop_ui::UiState::from_config(&config);
    state.services.active = true;
    state.services.is_elevated = is_elevated;
    btop_ui::render_frame(
        latest,
        &history,
        &state,
        &config,
        Size {
            width: 120,
            height: 40,
        },
    )
    .to_plain_text()
}

#[test]
fn golden_services_disabled_120x40() {
    let rendered = render_services_golden(false);
    insta::assert_snapshot!("services_disabled_120x40", rendered);
}

#[test]
fn golden_services_elevated_120x40() {
    let rendered = render_services_golden(true);
    insta::assert_snapshot!("services_elevated_120x40", rendered);
}

#[test]
fn golden_gpu0_box_120x40() {
    let cfg = Config {
        shown_boxes: "cpu gpu0 mem net proc".to_owned(),
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 120, 40);
    insta::assert_snapshot!("gpu0_box_120x40", rendered);
}

#[test]
fn golden_gpu0_box_200x60() {
    let cfg = Config {
        shown_boxes: "cpu gpu0 mem net proc".to_owned(),
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 200, 60);
    insta::assert_snapshot!("gpu0_box_200x60", rendered);
}

#[test]
fn golden_cpu_gpu_summary_120x40() {
    let cfg = Config {
        shown_boxes: "cpu".to_owned(),
        show_gpu_info: btop_config::ShowGpuInfo::On,
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 120, 40);
    insta::assert_snapshot!("cpu_gpu_summary_120x40", rendered);
}

#[test]
fn golden_cpu_gpu_summary_200x60() {
    let cfg = Config {
        shown_boxes: "cpu".to_owned(),
        show_gpu_info: btop_config::ShowGpuInfo::On,
        ..Config::default()
    };
    let rendered =
        render_fixture_with_config("win11-8core-single-gpu-desktop.jsonl", &cfg, 200, 60);
    insta::assert_snapshot!("cpu_gpu_summary_200x60", rendered);
}

#[test]
fn golden_dual_gpu_120x40() {
    let cfg = Config {
        shown_boxes: "cpu gpu0 gpu1 mem net proc".to_owned(),
        ..Config::default()
    };
    let rendered = render_fixture_with_config("win11-16core-dual-gpu-desktop.jsonl", &cfg, 120, 40);
    insta::assert_snapshot!("dual_gpu_120x40", rendered);
}

fn render_overlay_menu_golden(menu: btop_ui::OverlayMenu, width: u16, height: u16) -> String {
    let snapshots =
        parse_jsonl_file(&fixture_path("win11-16core-dual-gpu-desktop.jsonl")).expect("fixture");
    let mut history = UiHistory::default();
    for _ in 0..4 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    let config = Config::default();
    let mut state = btop_ui::UiState::from_config(&config);
    state.menu = Some(menu);
    btop_ui::render_frame(latest, &history, &state, &config, Size { width, height }).to_plain_text()
}

#[test]
fn golden_menu_main_80x24() {
    let rendered = render_overlay_menu_golden(btop_ui::OverlayMenu::main(), 80, 24);
    insta::assert_snapshot!("menu_main_80x24", rendered);
}

#[test]
fn golden_menu_main_120x40() {
    let rendered = render_overlay_menu_golden(btop_ui::OverlayMenu::main(), 120, 40);
    insta::assert_snapshot!("menu_main_120x40", rendered);
}

#[test]
fn golden_menu_options_80x24() {
    let rendered = render_overlay_menu_golden(btop_ui::OverlayMenu::options(), 80, 24);
    insta::assert_snapshot!("menu_options_80x24", rendered);
}

#[test]
fn golden_menu_options_120x40() {
    let rendered = render_overlay_menu_golden(btop_ui::OverlayMenu::options(), 120, 40);
    insta::assert_snapshot!("menu_options_120x40", rendered);
}

#[test]
fn golden_menu_help_80x24() {
    let rendered = render_overlay_menu_golden(btop_ui::OverlayMenu::help(), 80, 24);
    insta::assert_snapshot!("menu_help_80x24", rendered);
}

#[test]
fn golden_menu_help_120x40() {
    let rendered = render_overlay_menu_golden(btop_ui::OverlayMenu::help(), 120, 40);
    insta::assert_snapshot!("menu_help_120x40", rendered);
}

#[test]
fn golden_menu_messagebox_80x24() {
    let dialog = btop_ui::MessageBoxState::yes_no(
        "Reset Options",
        vec![
            "Restore all btop-windows options to their default values?".to_owned(),
            "Live theme and panel settings will update immediately.".to_owned(),
        ],
        btop_ui::MessageBoxAction::ResetOptionsToDefaults,
        false,
    );
    let rendered =
        render_overlay_menu_golden(btop_ui::OverlayMenu::message_box(dialog, None), 80, 24);
    insta::assert_snapshot!("menu_messagebox_80x24", rendered);
}

#[test]
fn golden_menu_messagebox_120x40() {
    let dialog = btop_ui::MessageBoxState::yes_no(
        "Reset Options",
        vec![
            "Restore all btop-windows options to their default values?".to_owned(),
            "Live theme and panel settings will update immediately.".to_owned(),
        ],
        btop_ui::MessageBoxAction::ResetOptionsToDefaults,
        false,
    );
    let rendered =
        render_overlay_menu_golden(btop_ui::OverlayMenu::message_box(dialog, None), 120, 40);
    insta::assert_snapshot!("menu_messagebox_120x40", rendered);
}

fn render_theme_golden(theme_name: &str) -> String {
    let snapshots =
        parse_jsonl_file(&fixture_path("win11-16core-dual-gpu-desktop.jsonl")).expect("fixture");
    let mut history = UiHistory::default();
    for _ in 0..8 {
        for snap in &snapshots {
            history.push(snap);
        }
    }
    let latest = snapshots.last().expect("non-empty fixture");
    let config = Config {
        color_theme: theme_name.to_owned(),
        shown_boxes: "cpu mem net proc".to_owned(),
        ..Config::default()
    };
    let grid = btop_ui::render_with_history(
        latest,
        &history,
        &config,
        Size {
            width: 120,
            height: 40,
        },
    );
    let palette = btop_ui::theme::ThemePalette::for_name(theme_name, true);
    let fmt_color = |c: btop_term::Color| match c {
        btop_term::Color::Reset => "Reset".to_owned(),
        btop_term::Color::Rgb(rgb) => format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b),
        btop_term::Color::Indexed(i) => format!("idx({i})"),
    };
    format!(
        "theme={} main_bg={} cpu_box={} mem_box={} net_box={} proc_box={} hi_fg={} cpu_grad=({},{},{})\n{}",
        theme_name,
        fmt_color(palette.main_bg),
        fmt_color(palette.cpu_box),
        fmt_color(palette.mem_box),
        fmt_color(palette.net_box),
        fmt_color(palette.proc_box),
        fmt_color(palette.hi_fg),
        fmt_color(palette.cpu_gradient(0.0)),
        fmt_color(palette.cpu_gradient(50.0)),
        fmt_color(palette.cpu_gradient(100.0)),
        grid.to_plain_text()
    )
}

#[test]
fn golden_theme_default_120x40() {
    insta::assert_snapshot!("theme_default_120x40", render_theme_golden("Default"));
}

#[test]
fn golden_theme_dracula_120x40() {
    insta::assert_snapshot!("theme_dracula_120x40", render_theme_golden("dracula"));
}

#[test]
fn golden_theme_tokyo_night_120x40() {
    insta::assert_snapshot!(
        "theme_tokyo_night_120x40",
        render_theme_golden("tokyo-night")
    );
}

#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
fn sample_fleet_snapshot() -> btop_model::FleetViewSnapshot {
    use btop_model::{
        DataState, DiskIoRate, FLEET_SCHEMA_VERSION, FleetNodeSnapshot, FleetViewNode,
        FleetViewSnapshot, INCOMPATIBLE_AGENT_REASON, NetIoRate, NodeSample, NodeStatus,
    };

    let base_ts = 1_795_375_245_000u64; // 10 minutes before 2026-11-22 19:30:45 UTC
    let end_ts = base_ts + 600_000;

    let mut home_hist = Vec::new();
    for step in 0..=120u64 {
        let wave = ((step as f32 * 0.25).sin() * 18.0 + 34.0).clamp(5.0, 95.0);
        home_hist.push(NodeSample {
            timestamp_ms: base_ts + step * 5_000,
            cpu_busy_pct: DataState::Available(wave),
            mem_used_bytes: (18_000_000_000u64).saturating_add(step * 40_000_000),
            mem_total_bytes: 64 * 1024 * 1024 * 1024,
            disk_max_used_pct: DataState::Available(68.4),
            disk_io: DataState::Available(DiskIoRate {
                read_bytes_per_sec: 12_500_000 + (step % 7) * 4_000_000,
                write_bytes_per_sec: 4_200_000 + (step % 5) * 1_500_000,
            }),
            net_io: DataState::Available(NetIoRate {
                rx_bytes_per_sec: 14_000_000 + (step % 9) * 2_000_000,
                tx_bytes_per_sec: 2_100_000 + (step % 4) * 500_000,
            }),
            uptime_secs: 4 * 86_400 + 12 * 3600 + step * 5,
        });
    }

    // `mini` includes a clean 2.5-minute sleep/offline gap in the middle of its 10m history.
    let mut mini_hist = Vec::new();
    for step in 0..=120u64 {
        if (40..=70).contains(&step) {
            continue;
        }
        let wave = ((step as f32 * 0.3).cos() * 24.0 + 52.0).clamp(8.0, 96.0);
        mini_hist.push(NodeSample {
            timestamp_ms: base_ts + step * 5_000,
            cpu_busy_pct: DataState::Available(wave),
            mem_used_bytes: 11 * 1024 * 1024 * 1024,
            mem_total_bytes: 32 * 1024 * 1024 * 1024,
            disk_max_used_pct: DataState::Available(47.2),
            disk_io: DataState::Available(DiskIoRate {
                read_bytes_per_sec: 3_000_000 + (step % 6) * 2_000_000,
                write_bytes_per_sec: 1_500_000 + (step % 4) * 1_000_000,
            }),
            net_io: DataState::Available(NetIoRate {
                rx_bytes_per_sec: 6_500_000 + (step % 5) * 1_200_000,
                tx_bytes_per_sec: 8_200_000 + (step % 6) * 900_000,
            }),
            uptime_secs: 18 * 86_400 + 6 * 3600 + step * 5,
        });
    }

    // `air` is Stale (timed out 28s ago) and has disk_io Unavailable (macOS v1).
    let mut air_hist = Vec::new();
    for step in 0..=114u64 {
        air_hist.push(NodeSample {
            timestamp_ms: base_ts + step * 5_000,
            cpu_busy_pct: DataState::Available(14.0 + (step % 8) as f32 * 2.5),
            mem_used_bytes: 14 * 1024 * 1024 * 1024,
            mem_total_bytes: 24 * 1024 * 1024 * 1024,
            disk_max_used_pct: DataState::Available(73.0),
            disk_io: DataState::Unavailable("macOS disk I/O unavailable in v1".to_owned()),
            net_io: DataState::Available(NetIoRate {
                rx_bytes_per_sec: 850_000,
                tx_bytes_per_sec: 220_000,
            }),
            uptime_secs: 2 * 86_400 + 4 * 3600,
        });
    }

    FleetViewSnapshot {
        captured_at_ms: end_ts,
        nodes: vec![
            FleetViewNode {
                info: FleetNodeSnapshot {
                    name: "home".to_owned(),
                    host: "home".to_owned(),
                    port: 9127,
                    status: NodeStatus::Online,
                    compatibility: DataState::Available(FLEET_SCHEMA_VERSION),
                    schema_version: Some(FLEET_SCHEMA_VERSION),
                    agent_version: Some("0.3.0".to_owned()),
                    os: Some("windows".to_owned()),
                    arch: Some("x86_64".to_owned()),
                    interval_ms: Some(5_000),
                    sample_age_ms: Some(1_200),
                    last_seen_ms: Some(end_ts),
                    last_error: None,
                    sample_count: home_hist.len(),
                    latest: home_hist.last().cloned(),
                },
                history: home_hist,
            },
            FleetViewNode {
                info: FleetNodeSnapshot {
                    name: "mini".to_owned(),
                    host: "mini".to_owned(),
                    port: 9127,
                    status: NodeStatus::Online,
                    compatibility: DataState::Available(FLEET_SCHEMA_VERSION),
                    schema_version: Some(FLEET_SCHEMA_VERSION),
                    agent_version: Some("0.3.0".to_owned()),
                    os: Some("linux".to_owned()),
                    arch: Some("x86_64".to_owned()),
                    interval_ms: Some(5_000),
                    sample_age_ms: Some(2_000),
                    last_seen_ms: Some(end_ts),
                    last_error: None,
                    sample_count: mini_hist.len(),
                    latest: mini_hist.last().cloned(),
                },
                history: mini_hist,
            },
            FleetViewNode {
                info: FleetNodeSnapshot {
                    name: "air".to_owned(),
                    host: "air".to_owned(),
                    port: 9127,
                    status: NodeStatus::Stale,
                    compatibility: DataState::Available(FLEET_SCHEMA_VERSION),
                    schema_version: Some(FLEET_SCHEMA_VERSION),
                    agent_version: Some("0.3.0".to_owned()),
                    os: Some("macos".to_owned()),
                    arch: Some("aarch64".to_owned()),
                    interval_ms: Some(5_000),
                    sample_age_ms: Some(28_000),
                    last_seen_ms: Some(end_ts - 28_000),
                    last_error: Some("poll timed out".to_owned()),
                    sample_count: air_hist.len(),
                    latest: air_hist.last().cloned(),
                },
                history: air_hist,
            },
            FleetViewNode {
                info: FleetNodeSnapshot {
                    name: "laptop".to_owned(),
                    host: "laptop".to_owned(),
                    port: 9127,
                    status: NodeStatus::Offline,
                    compatibility: DataState::WarmingUp,
                    schema_version: None,
                    agent_version: None,
                    os: Some("windows".to_owned()),
                    arch: Some("x86_64".to_owned()),
                    interval_ms: Some(5_000),
                    sample_age_ms: None,
                    last_seen_ms: Some(end_ts - 180_000),
                    last_error: Some("connection refused".to_owned()),
                    sample_count: 0,
                    latest: None,
                },
                history: Vec::new(),
            },
            FleetViewNode {
                info: FleetNodeSnapshot {
                    name: "future-box".to_owned(),
                    host: "future-box".to_owned(),
                    port: 9127,
                    status: NodeStatus::Offline,
                    compatibility: DataState::Unavailable(INCOMPATIBLE_AGENT_REASON.to_owned()),
                    schema_version: Some(2),
                    agent_version: Some("2.0.0".to_owned()),
                    os: Some("linux".to_owned()),
                    arch: Some("aarch64".to_owned()),
                    interval_ms: Some(5_000),
                    sample_age_ms: None,
                    last_seen_ms: Some(end_ts),
                    last_error: Some(INCOMPATIBLE_AGENT_REASON.to_owned()),
                    sample_count: 0,
                    latest: None,
                },
                history: Vec::new(),
            },
        ],
    }
}

fn render_fleet_golden(selected: usize, width: u16, height: u16) -> String {
    let snap = sample_fleet_snapshot();
    let config = Config::default();
    let state = btop_ui::FleetViewState {
        selected,
        scroll_offset: 0,
        tz_offset_secs: 0,
        can_toggle_local: true,
        resolved_theme: None,
    };
    btop_ui::render_fleet_frame(&snap, &state, &config, Size { width, height }).to_plain_text()
}

#[test]
fn golden_fleet_view_80x24() {
    insta::assert_snapshot!("fleet_view_80x24", render_fleet_golden(1, 80, 24));
}

#[test]
fn golden_fleet_view_120x40() {
    insta::assert_snapshot!("fleet_view_120x40", render_fleet_golden(1, 120, 40));
}

#[test]
fn golden_fleet_view_200x60() {
    insta::assert_snapshot!("fleet_view_200x60", render_fleet_golden(1, 200, 60));
}
