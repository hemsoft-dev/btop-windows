//! Shared CLI entry point used by both `btop` (Windows) and `btop-fleet` (Unix).

use std::ffi::OsString;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(not(unix))]
use btop_collect::{FreqMode, LiveCollector};
use btop_collect::{LiveNodeCollector, NodeSampleSource, ReplaySource, SnapshotSource};
use btop_config::{Config, parse_fleet_nodes};
use btop_fleet::{
    AgentMetadata, AgentServer, BackoffConfig, DEFAULT_POLL_TIMEOUT, FleetError, FleetNodeConfig,
    LocalInterfaceAddr, RingConfig, ServerConfig, SharedRing, TailscaleBindOptions,
    poll_fleet_once, start_tailscale_server_with_backoff, validate_bind_addr,
    validate_explicit_bind_addr,
};
use btop_model::{
    DEFAULT_AGENT_INTERVAL_SECS, DEFAULT_AGENT_RETENTION_MINS, DEFAULT_FLEET_PORT, HeadlessQuery,
    JsonFleetEnvelope, JsonSections, JsonSnapshotEnvelope, MAX_AGENT_INTERVAL_SECS,
    MAX_AGENT_RETENTION_MINS, MIN_AGENT_INTERVAL_SECS, MIN_AGENT_RETENTION_MINS, ProcSortField,
    QueryFilter, SchemaMode, ServiceStateFilter, build_json_schema, diagnose_fleet,
};
use btop_sys::{
    BoundedStdout, TimerWake, UnbufferedStdout, WaitableWakeTimer, enumerate_local_interface_addrs,
    install_headless_ctrl_c_handler,
};
use btop_term::CrosstermInput;
use clap::error::ErrorKind;
use clap::{Args, CommandFactory as _, FromArgMatches as _, Parser, Subcommand};

use crate::headless::{
    DEFAULT_INTERVAL_MS, DEFAULT_LIVE_SAMPLE_MS, HeadlessContext, HeadlessJsonOptions,
    HeadlessStreamOptions, HeadlessSummaryOptions, InterruptibleWriteError, MAX_INTERVAL_MS,
    MAX_SAMPLE_MS, MAX_SUMMARY_WINDOW_MS, MIN_INTERVAL_MS, collect_headless_snapshot,
    collect_headless_summary, raw_args_request_json, raw_args_request_pretty,
    stream_headless_snapshots, write_json_envelope, write_json_error, write_json_summary,
    write_json_summary_interruptible,
};
use crate::{AppError, ConfigOverrides, LiveActionHooks, load_config, run_tui_loop};

#[derive(Debug, Parser)]
#[command(
    name = "btop",
    version,
    about = "Native terminal resource monitor inspired by aristocratos/btop"
)]
struct Cli {
    /// Path to a config file
    #[arg(short = 'c', long = "config", value_name = "FILE")]
    config_file: Option<PathBuf>,

    /// Start in debug mode with additional logs and metrics
    #[arg(short = 'd', long = "debug")]
    debug: bool,

    /// Set a process/service filter (prefix with '!' for regex)
    #[arg(short = 'f', long = "filter", value_name = "FILTER")]
    filter: Option<String>,

    /// Override automatic UTF locale/capability detection
    #[arg(long = "force-utf")]
    force_utf: bool,

    /// Disable true color, use 256 colors only
    #[arg(short = 'l', long = "low-color")]
    low_color: bool,

    /// Start with a preset (0-9)
    #[arg(short = 'p', long = "preset", value_parser = clap::value_parser!(u8).range(0..=9))]
    preset: Option<u8>,

    /// Force TTY mode with ASCII graph symbols and 16 colors only
    #[arg(short = 't', long = "tty", conflicts_with = "no_tty")]
    tty: bool,

    /// Force disable TTY mode
    #[arg(long = "no-tty", conflicts_with = "tty")]
    no_tty: bool,

    /// Path to a custom themes directory
    #[arg(long = "themes-dir", value_name = "DIR")]
    themes_dir: Option<PathBuf>,

    /// Set initial update rate in milliseconds (>= 100)
    #[arg(short = 'u', long = "update", value_name = "MS")]
    update_ms: Option<u32>,

    /// Print default config to standard output and exit
    #[arg(long = "default-config", conflicts_with = "json")]
    default_config: bool,

    /// Record timestamped Snapshot JSONL stream to file
    #[arg(long = "record", value_name = "FILE", conflicts_with = "json")]
    record: Option<PathBuf>,

    /// Replay a recorded Snapshot JSONL stream instead of querying live OS telemetry
    #[arg(long = "replay", value_name = "FILE")]
    replay: Option<PathBuf>,

    /// Emit structured JSON telemetry to stdout without starting the interactive TUI
    #[arg(long = "json")]
    json: bool,

    /// Pretty-print JSON output (requires --json)
    #[arg(long = "pretty", requires = "json")]
    pretty: bool,

    /// Comma-separated telemetry sections for --json (cpu,mem,disks,net,procs,services,gpus,battery,all)
    #[arg(long = "sections", value_name = "LIST", requires = "json")]
    sections: Option<String>,

    /// Warmup sampling window in milliseconds for --json live delta metrics (0-10000, default 500)
    #[arg(
        long = "sample-ms",
        value_name = "MS",
        requires = "json",
        value_parser = clap::value_parser!(u64).range(0..=MAX_SAMPLE_MS)
    )]
    sample_ms: Option<u64>,

    /// Limit returned processes (or top-level trees with --tree) in --json mode (0 = unlimited)
    #[arg(long = "top", value_name = "N", requires = "json")]
    top: Option<usize>,

    /// Sort field for --json process output (cpu, mem, pid, name, threads, io)
    #[arg(long = "sort", value_name = "FIELD", requires = "json")]
    sort: Option<String>,

    /// Reverse the process sort order in --json mode
    #[arg(long = "reverse", requires = "json")]
    reverse: bool,

    /// Scope --json process output to a PID plus its verified ancestors and descendants
    #[arg(long = "pid", value_name = "PID", requires = "json")]
    pid: Option<u32>,

    /// Emit nested parent-child process tree graph with subtree totals in --json mode
    #[arg(long = "tree", requires = "json")]
    tree: bool,

    /// Filter Windows Services by state in --json mode (all, running, stopped)
    #[arg(long = "services-state", value_name = "STATE", requires = "json")]
    services_state: Option<String>,

    /// Number of samples to stream as NDJSON (0 = stream until Ctrl+C or broken pipe; requires --json)
    #[arg(long = "count", value_name = "N", requires = "json")]
    count: Option<usize>,

    /// Sampling interval in milliseconds for --count streaming or --summary mode (100-60000, default 1000)
    #[arg(
        long = "interval-ms",
        value_name = "MS",
        requires = "json",
        value_parser = clap::value_parser!(u64).range(MIN_INTERVAL_MS..=MAX_INTERVAL_MS)
    )]
    interval_ms: Option<u64>,

    /// Aggregate a multi-sample time window into one compact JSON summary object (requires --json)
    #[arg(long = "summary", requires = "json")]
    summary: bool,

    /// Target window duration in milliseconds for --summary mode (100-300000, default 3000 live)
    #[arg(
        long = "window-ms",
        value_name = "MS",
        requires = "summary",
        value_parser = clap::value_parser!(u64).range(MIN_INTERVAL_MS..=MAX_SUMMARY_WINDOW_MS)
    )]
    window_ms: Option<u64>,

    /// Include a compact timestamped scalar series array inside --summary JSON output
    #[arg(long = "include-series", requires = "summary")]
    include_series: bool,

    /// Attach pure deterministic system health and bottleneck diagnostics to --json output
    #[arg(long = "diagnose", requires = "json")]
    diagnose: bool,

    /// Print Draft 2020-12 JSON Schema for headless --json output and exit (all, snapshot, summary, diagnose, error, fleet)
    #[arg(
        long = "schema",
        value_name = "MODE",
        num_args = 0..=1,
        default_missing_value = "all",
        conflicts_with_all = ["json", "default_config", "record"]
    )]
    schema: Option<String>,

    #[command(subcommand)]
    command: Option<CliSubcommand>,
}

#[derive(Debug, Subcommand)]
enum CliSubcommand {
    /// Run the permanently read-only Tailscale Fleet Agent HTTP ring server
    Agent(AgentArgs),
    /// Open permanently read-only Fleet View TUI or emit headless Fleet JSON telemetry
    Fleet(FleetArgs),
}

#[derive(Debug, Args)]
struct FleetArgs {
    /// Comma-separated Tailscale Fleet Agent targets (host[:port], overrides `fleet_nodes` in btop.conf)
    #[arg(long = "nodes", value_name = "LIST")]
    nodes: Option<String>,

    /// Emit structured JSON Fleet telemetry to stdout without opening the interactive TUI
    #[arg(long = "json")]
    json: bool,

    /// Pretty-print JSON output (requires --json)
    #[arg(long = "pretty", requires = "json")]
    pretty: bool,

    /// Attach pure deterministic Fleet health and bottleneck diagnostics (requires --json)
    #[arg(long = "diagnose", requires = "json")]
    diagnose: bool,

    /// Per-node HTTP poll timeout in milliseconds for --json mode (100-30000, default 2000)
    #[arg(
        long = "timeout-ms",
        value_name = "MS",
        requires = "json",
        value_parser = clap::value_parser!(u64).range(100..=30_000)
    )]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Args)]
struct AgentArgs {
    /// Explicit bind address (Tailscale IP or loopback 127.0.0.1:PORT; never 0.0.0.0)
    #[arg(long = "bind", value_name = "IP:PORT", conflicts_with = "port")]
    bind: Option<SocketAddr>,

    /// TCP port used when auto-detecting the local Tailscale IP (1-65535, default 9127)
    #[arg(
        long = "port",
        value_name = "PORT",
        value_parser = clap::value_parser!(u16).range(1..=65535)
    )]
    port: Option<u16>,

    /// Sampling interval in seconds (1-60, default 5)
    #[arg(
        long = "interval",
        value_name = "SECS",
        default_value_t = DEFAULT_AGENT_INTERVAL_SECS,
        value_parser = clap::value_parser!(u64).range(MIN_AGENT_INTERVAL_SECS..=MAX_AGENT_INTERVAL_SECS)
    )]
    interval_secs: u64,

    /// In-memory Ring retention window in minutes (1-60, default 10)
    #[arg(
        long = "retention",
        value_name = "MINS",
        default_value_t = DEFAULT_AGENT_RETENTION_MINS,
        value_parser = clap::value_parser!(u64).range(MIN_AGENT_RETENTION_MINS..=MAX_AGENT_RETENTION_MINS)
    )]
    retention_mins: u64,
}

fn emit_error(json_mode: bool, pretty: bool, code: &str, message: &str) {
    if json_mode {
        write_json_error(&mut io::stderr().lock(), code, message, pretty);
    } else {
        eprintln!("error: {message}");
    }
}

fn parse_cli_or_exit(bin_name: &'static str, raw_args: &[OsString]) -> Result<Cli, ExitCode> {
    let matches_res = Cli::command()
        .name(bin_name)
        .bin_name(bin_name)
        .try_get_matches_from(raw_args);
    match matches_res.and_then(|matches| Cli::from_arg_matches(&matches)) {
        Ok(cli) => Ok(cli),
        Err(err) => {
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                let _ = err.print();
                return Err(ExitCode::SUCCESS);
            }
            if raw_args_request_json(raw_args) {
                let pretty = raw_args_request_pretty(raw_args);
                let message = err.render().to_string();
                write_json_error(
                    &mut io::stderr().lock(),
                    "cli_usage",
                    message.trim(),
                    pretty,
                );
                return Err(ExitCode::from(2));
            }
            let _ = err.print();
            let code = u8::try_from(err.exit_code()).unwrap_or(2);
            Err(ExitCode::from(code))
        }
    }
}

fn parse_headless_params(
    cli: &Cli,
) -> Result<(JsonSections, HeadlessQuery, QueryFilter), ExitCode> {
    if cli.summary && cli.count == Some(0) {
        emit_error(
            true,
            cli.pretty,
            "cli_usage",
            "--count 0 (continuous streaming) cannot be combined with --summary; specify a positive --count or --window-ms",
        );
        return Err(ExitCode::from(2));
    }

    if !cli.summary && cli.count.is_some() && cli.pretty {
        emit_error(
            true,
            cli.pretty,
            "cli_usage",
            "--pretty cannot be combined with streaming --count without --summary (NDJSON requires one JSON object per line)",
        );
        return Err(ExitCode::from(2));
    }

    let sections = match cli.sections.as_deref() {
        Some(spec) => match JsonSections::parse_csv(spec) {
            Ok(parsed) => parsed,
            Err(msg) => {
                emit_error(true, cli.pretty, "cli_usage", &msg);
                return Err(ExitCode::from(2));
            }
        },
        None => JsonSections::all(),
    };

    if cli.summary
        && !sections.cpu
        && !sections.mem
        && !sections.disks
        && !sections.net
        && !sections.procs
        && !sections.gpus
        && !sections.battery
    {
        emit_error(
            true,
            cli.pretty,
            "cli_usage",
            "--summary does not support --sections services alone; include at least one time-series section (cpu, mem, disks, net, procs, gpus, battery)",
        );
        return Err(ExitCode::from(2));
    }

    let sort = match cli.sort.as_deref() {
        Some(val) => match ProcSortField::parse_str(val) {
            Ok(field) => field,
            Err(msg) => {
                emit_error(true, cli.pretty, "cli_usage", &msg);
                return Err(ExitCode::from(2));
            }
        },
        None => ProcSortField::Cpu,
    };

    let services_state = match cli.services_state.as_deref() {
        Some(val) => match ServiceStateFilter::parse_str(val) {
            Ok(state) => state,
            Err(msg) => {
                emit_error(true, cli.pretty, "cli_usage", &msg);
                return Err(ExitCode::from(2));
            }
        },
        None => ServiceStateFilter::All,
    };

    let compiled_filter = match QueryFilter::compile(cli.filter.as_deref()) {
        Ok(compiled) => compiled,
        Err(msg) => {
            emit_error(true, cli.pretty, "cli_usage", &msg);
            return Err(ExitCode::from(2));
        }
    };

    let query = HeadlessQuery {
        top: cli.top,
        sort,
        reversed: cli.reverse,
        filter: cli.filter.clone(),
        pid: cli.pid,
        tree: cli.tree,
        services_state,
    };
    Ok((sections, query, compiled_filter))
}

fn build_snapshot_source(
    bin_name: &str,
    cli: &Cli,
    config: &Config,
) -> Result<Box<dyn SnapshotSource>, ExitCode> {
    if let Some(replay_path) = cli.replay.as_deref() {
        match ReplaySource::from_path(replay_path) {
            Ok(replay) => Ok(Box::new(if cli.json {
                replay.with_looping(false)
            } else {
                replay
            })),
            Err(err) => {
                emit_error(
                    cli.json,
                    cli.pretty,
                    "replay_error",
                    &format!("failed to load --replay '{}': {err}", replay_path.display()),
                );
                Err(ExitCode::FAILURE)
            }
        }
    } else {
        #[cfg(unix)]
        {
            let _ = config;
            // Per ADR-0003, live Unix monitoring runs through `btop-fleet` to avoid colliding with
            // upstream `btop`; keep the `btop` binary replay/schema-only on Unix.
            if bin_name != "btop-fleet" {
                emit_error(
                    cli.json,
                    cli.pretty,
                    "collector_error",
                    "live Unix telemetry is provided by `btop-fleet`; use `btop-fleet` or pass `--replay <file>`",
                );
                return Err(ExitCode::FAILURE);
            }
            match btop_collect::UnixLiveCollector::new() {
                Ok(live) => Ok(Box::new(live)),
                Err(err) => {
                    emit_error(
                        cli.json,
                        cli.pretty,
                        "collector_error",
                        &format!("failed to initialize live telemetry collector: {err}"),
                    );
                    Err(ExitCode::FAILURE)
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = bin_name;
            let freq_mode = FreqMode::from_config_str(&config.freq_mode);
            match LiveCollector::with_options(freq_mode, config.nvml_measure_pcie_speeds) {
                Ok(live) => Ok(Box::new(live)),
                Err(err) => {
                    emit_error(
                        cli.json,
                        cli.pretty,
                        "collector_error",
                        &format!("failed to initialize live telemetry collector: {err}"),
                    );
                    Err(ExitCode::FAILURE)
                }
            }
        }
    }
}

/// Runs the CLI application under the given binary name (`"btop"` on Windows) with optional
/// link-isolated live process and service action hooks provided by the binary entry point.
pub fn run_cli(bin_name: &'static str, live_actions: Option<LiveActionHooks>) -> ExitCode {
    run_cli_with_actions(bin_name, live_actions)
}

/// Runs the CLI application in permanently read-only mode (`"btop-fleet"`), never linking or
/// invoking process termination, priority changes, or service control code.
pub fn run_cli_read_only(bin_name: &'static str) -> ExitCode {
    run_cli_with_actions(bin_name, None)
}

fn run_cli_with_actions(bin_name: &'static str, live_actions: Option<LiveActionHooks>) -> ExitCode {
    btop_sys::harden_process_startup();

    let raw_args: Vec<OsString> = std::env::args_os().collect();
    let cli = match parse_cli_or_exit(bin_name, &raw_args) {
        Ok(cli) => cli,
        Err(code) => return code,
    };

    if let Some(CliSubcommand::Agent(ref agent_args)) = cli.command {
        if has_conflicting_agent_top_level_flags(&cli) {
            eprintln!("error: top-level TUI/--json/--replay flags cannot be combined with `agent`");
            return ExitCode::from(2);
        }
        return run_agent(bin_name, agent_args);
    }

    if let Some(CliSubcommand::Fleet(ref fleet_args)) = cli.command {
        if has_conflicting_fleet_top_level_flags(&cli) {
            emit_error(
                fleet_args.json,
                fleet_args.pretty,
                "cli_usage",
                "top-level --json/--replay/--record/--schema/--default-config flags cannot be combined with `fleet`",
            );
            return ExitCode::from(2);
        }
        return run_fleet(&cli, fleet_args);
    }

    if cli.default_config {
        print!("{}", Config::render_default_conf());
        return ExitCode::SUCCESS;
    }

    if let Some(mode_raw) = cli.schema.as_deref() {
        return run_schema_output(mode_raw);
    }

    let headless_params = if cli.json {
        match parse_headless_params(&cli) {
            Ok(params) => Some(params),
            Err(code) => return code,
        }
    } else {
        None
    };

    let overrides = ConfigOverrides {
        update_ms: cli.update_ms,
        preset: cli.preset,
        filter: cli.filter.clone(),
        themes_dir: cli.themes_dir.clone(),
        force_tty: cli.tty,
        low_color: cli.low_color,
    };

    let config = match load_config(cli.config_file.as_deref(), &overrides) {
        Ok(cfg) => cfg,
        Err(err) => {
            emit_error(
                cli.json,
                cli.pretty,
                "config_error",
                &format!("failed to load config: {err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    let is_replay = cli.replay.is_some();
    let mut source = match build_snapshot_source(bin_name, &cli, &config) {
        Ok(src) => src,
        Err(code) => return code,
    };

    if let Some((sections, query, compiled_filter)) = headless_params {
        return dispatch_headless(
            source.as_mut(),
            &cli,
            is_replay,
            sections,
            &query,
            &compiled_filter,
        );
    }

    let mut input = CrosstermInput;
    match run_tui_loop(
        source,
        cli.record.as_deref(),
        &mut input,
        config,
        cli.config_file.as_deref(),
        &overrides,
        live_actions,
    ) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn has_conflicting_fleet_top_level_flags(cli: &Cli) -> bool {
    cli.filter.is_some()
        || cli.preset.is_some()
        || cli.update_ms.is_some()
        || cli.default_config
        || cli.record.is_some()
        || cli.replay.is_some()
        || cli.json
        || cli.schema.is_some()
}

fn run_fleet(cli: &Cli, args: &FleetArgs) -> ExitCode {
    use std::io::Write as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    let overrides = ConfigOverrides {
        update_ms: None,
        preset: None,
        filter: None,
        themes_dir: cli.themes_dir.clone(),
        force_tty: cli.tty,
        low_color: cli.low_color,
    };

    let config = match load_config(cli.config_file.as_deref(), &overrides) {
        Ok(cfg) => cfg,
        Err(err) => {
            emit_error(
                args.json,
                args.pretty,
                "config_error",
                &format!("failed to load config: {err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    let raw_nodes = args.nodes.as_deref().unwrap_or(config.fleet_nodes.as_str());
    let parsed_targets = match parse_fleet_nodes(raw_nodes) {
        Ok(targets) => targets,
        Err(err) => {
            emit_error(
                args.json,
                args.pretty,
                "cli_usage",
                &format!("invalid fleet node list: {err}"),
            );
            return ExitCode::from(2);
        }
    };

    if parsed_targets.is_empty() {
        emit_error(
            args.json,
            args.pretty,
            "cli_usage",
            "no fleet nodes configured; pass `--nodes <host1,host2>` or set `fleet_nodes` in btop.conf",
        );
        return ExitCode::from(2);
    }

    let targets: Vec<FleetNodeConfig> = parsed_targets
        .into_iter()
        .map(|t| FleetNodeConfig {
            name: t.name,
            host: t.host,
            port: t.port,
        })
        .collect();

    if args.json {
        let timeout = args
            .timeout_ms
            .map_or(DEFAULT_POLL_TIMEOUT, Duration::from_millis);
        let nodes = poll_fleet_once(&targets, timeout);
        let captured_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let diagnostics = args.diagnose.then(|| diagnose_fleet(&nodes));
        let envelope = JsonFleetEnvelope::new(
            env!("CARGO_PKG_VERSION"),
            captured_at_ms,
            nodes,
            diagnostics,
        );
        let serialized = if args.pretty {
            serde_json::to_string_pretty(&envelope)
        } else {
            serde_json::to_string(&envelope)
        };
        let Ok(payload) = serialized else {
            emit_error(
                true,
                args.pretty,
                "serialize_error",
                "failed to serialize fleet JSON envelope",
            );
            return ExitCode::FAILURE;
        };
        let mut stdout = io::stdout().lock();
        if writeln!(stdout, "{payload}").is_err() || stdout.flush().is_err() {
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut input = CrosstermInput;
    match crate::fleet_tui::run_fleet_tui_loop(targets, &mut input, &config, &overrides) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn has_conflicting_agent_top_level_flags(cli: &Cli) -> bool {
    cli.config_file.is_some()
        || cli.debug
        || cli.filter.is_some()
        || cli.force_utf
        || cli.low_color
        || cli.preset.is_some()
        || cli.tty
        || cli.no_tty
        || cli.themes_dir.is_some()
        || cli.update_ms.is_some()
        || cli.default_config
        || cli.record.is_some()
        || cli.replay.is_some()
        || cli.json
        || cli.schema.is_some()
}

fn discover_local_fleet_addrs() -> Result<Vec<LocalInterfaceAddr>, String> {
    enumerate_local_interface_addrs().map(|addrs| {
        addrs
            .into_iter()
            .map(|a| LocalInterfaceAddr {
                interface_name: a.interface_name,
                description: a.description,
                is_point_to_point: a.is_point_to_point,
                ip: a.ip,
            })
            .collect()
    })
}

fn start_agent_server<W>(
    bin_name: &str,
    args: &AgentArgs,
    shared: &SharedRing,
    stop_flag: &Arc<AtomicBool>,
    waiter: &mut W,
) -> Result<AgentServer, ExitCode>
where
    W: FnMut(Duration) -> bool,
{
    if let Some(addr) = args.bind {
        let prechecked = validate_bind_addr(addr).map_err(|err| {
            eprintln!("error: {err}");
            ExitCode::from(2)
        })?;
        let local_addrs = if prechecked.ip().is_loopback() {
            Vec::new()
        } else {
            discover_local_fleet_addrs().map_err(|err| {
                eprintln!("error: failed to verify Tailscale interface ownership: {err}");
                ExitCode::FAILURE
            })?
        };
        let validated = validate_explicit_bind_addr(prechecked, &local_addrs).map_err(|err| {
            eprintln!("error: {err}");
            ExitCode::from(2)
        })?;
        return AgentServer::start(
            validated,
            shared,
            Arc::clone(stop_flag),
            ServerConfig::default(),
        )
        .map_err(|err| {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        });
    }

    let port = args.port.unwrap_or(DEFAULT_FLEET_PORT);
    start_tailscale_server_with_backoff(
        TailscaleBindOptions {
            port,
            server: ServerConfig::default(),
            backoff: BackoffConfig::default(),
        },
        shared,
        stop_flag,
        discover_local_fleet_addrs,
        waiter,
        |attempt, delay, err| {
            if attempt == 1 || attempt % 5 == 0 {
                if let Some(reason) = err {
                    eprintln!(
                        "{bin_name} agent: waiting for Tailscale interface ({reason}); retrying in {}s",
                        delay.as_secs()
                    );
                } else {
                    eprintln!(
                        "{bin_name} agent: waiting for Tailscale IP (100.64.0.0/10 or fd7a:115c:a1e0::/48); retrying in {}s",
                        delay.as_secs()
                    );
                }
            }
        },
    )
    .map_err(|err| match err {
        FleetError::BindCancelled => ExitCode::SUCCESS,
        other => {
            eprintln!("error: {other}");
            ExitCode::FAILURE
        }
    })
}

fn run_agent(bin_name: &str, args: &AgentArgs) -> ExitCode {
    #[cfg(unix)]
    if bin_name != "btop-fleet" {
        eprintln!(
            "error: live Unix Fleet Agent is provided by `btop-fleet`; run `btop-fleet agent`"
        );
        return ExitCode::FAILURE;
    }

    let ring_cfg = match RingConfig::new(args.interval_secs, args.retention_mins) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    let (stop_flag, mut waiter) = setup_interruptible_wait();
    let shared = SharedRing::new(ring_cfg, AgentMetadata::current(env!("CARGO_PKG_VERSION")));
    let server = match start_agent_server(bin_name, args, &shared, &stop_flag, &mut waiter) {
        Ok(srv) => srv,
        Err(code) => return code,
    };

    let mut prev_start_mono = Instant::now();
    let mut prev_start_ts_ms = shared.now_ms();
    let mut collector = match LiveNodeCollector::new() {
        Ok(c) => c,
        Err(err) => {
            server.shutdown();
            eprintln!("error: failed to initialize fleet agent collector: {err}");
            return ExitCode::FAILURE;
        }
    };

    let warmup = Duration::from_millis(250).min(Duration::from_millis(ring_cfg.interval_ms()));
    if waiter(warmup) {
        collect_and_record_agent_sample(
            &mut collector,
            &shared,
            &mut prev_start_mono,
            &mut prev_start_ts_ms,
        );
    }

    if !stop_flag.load(Ordering::SeqCst) {
        eprintln!(
            "{bin_name} agent listening on http://{}/v1/samples (interval={}s, retention={}m)",
            server.local_addr(),
            ring_cfg.interval_secs(),
            ring_cfg.retention_mins()
        );
    }

    let interval = Duration::from_millis(ring_cfg.interval_ms());
    while !stop_flag.load(Ordering::SeqCst) {
        if !waiter(interval) {
            break;
        }
        collect_and_record_agent_sample(
            &mut collector,
            &shared,
            &mut prev_start_mono,
            &mut prev_start_ts_ms,
        );
    }

    server.shutdown();
    ExitCode::SUCCESS
}

/// Brackets host sampling with pre-collection and post-collection timestamps so every subsystem's
/// delta span is upper-bounded by `post(k) - pre(k - 1)` across both monotonic and Agent wall
/// clocks. If a host suspends between two subsystem counter reads during tick `k`, both tick `k`
/// and tick `k + 1` drop stale rate deltas until every subsystem has a fresh post-wake baseline.
fn collect_and_record_agent_sample(
    collector: &mut LiveNodeCollector,
    shared: &SharedRing,
    prev_start_mono: &mut Instant,
    prev_start_ts_ms: &mut u64,
) {
    let pre_mono = Instant::now();
    let pre_ts_ms = shared.now_ms();
    if let Ok(mut sample) = collector.next_node_sample(0) {
        let post_mono = Instant::now();
        let post_ts_ms = shared.next_sample_timestamp_ms();
        let mono_span = u64::try_from(
            post_mono
                .saturating_duration_since(*prev_start_mono)
                .as_millis(),
        )
        .unwrap_or(u64::MAX);
        let clock_span = post_ts_ms.saturating_sub(*prev_start_ts_ms);
        let effective_span = mono_span.max(clock_span);
        sample.timestamp_ms = post_ts_ms;
        *prev_start_mono = pre_mono;
        *prev_start_ts_ms = pre_ts_ms;
        shared.push_sample(sample, Some(effective_span));
    }
}

fn run_schema_output(mode_raw: &str) -> ExitCode {
    let mode = match SchemaMode::parse_str(mode_raw) {
        Ok(mode) => mode,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let schema = build_json_schema(mode);
    match serde_json::to_string_pretty(&schema) {
        Ok(text) => {
            use std::io::Write as _;
            let mut stdout = io::stdout().lock();
            if let Err(err) = writeln!(stdout, "{text}").and_then(|()| stdout.flush()) {
                if err.kind() == io::ErrorKind::BrokenPipe {
                    return ExitCode::SUCCESS;
                }
                eprintln!("error: failed to write JSON schema: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: failed to serialize JSON schema: {err}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch_headless(
    source: &mut dyn SnapshotSource,
    cli: &Cli,
    is_replay: bool,
    sections: JsonSections,
    query: &HeadlessQuery,
    compiled_filter: &QueryFilter,
) -> ExitCode {
    let ctx = HeadlessContext {
        query,
        filter: compiled_filter,
        btop_version: env!("CARGO_PKG_VERSION"),
    };

    if cli.summary {
        let options = HeadlessSummaryOptions {
            sections,
            explicit_sample_ms: cli.sample_ms,
            count: cli.count,
            window_ms: cli.window_ms,
            interval_ms: cli.interval_ms.unwrap_or(DEFAULT_INTERVAL_MS),
            include_series: cli.include_series,
            pretty: cli.pretty,
            is_replay,
            diagnose: cli.diagnose,
        };
        return run_headless_summary(source, options, ctx);
    }

    if let Some(count) = cli.count {
        let sample_ms = cli
            .sample_ms
            .unwrap_or(if is_replay { 0 } else { DEFAULT_LIVE_SAMPLE_MS });
        let options = HeadlessStreamOptions {
            sections,
            sample_ms,
            count,
            interval_ms: cli.interval_ms.unwrap_or(DEFAULT_INTERVAL_MS),
            is_replay,
            diagnose: cli.diagnose,
        };
        return run_headless_stream(source, options, ctx);
    }

    let sample_ms = cli
        .sample_ms
        .unwrap_or(if is_replay { 0 } else { DEFAULT_LIVE_SAMPLE_MS });
    let options = HeadlessJsonOptions {
        sections,
        sample_ms,
        pretty: cli.pretty,
        is_replay,
        diagnose: cli.diagnose,
    };
    run_headless_json(source, options, query, compiled_filter)
}

fn setup_interruptible_wait() -> (Arc<AtomicBool>, Box<dyn FnMut(Duration) -> bool>) {
    if let Ok((timer, waker)) = WaitableWakeTimer::new() {
        let stop_flag = install_headless_ctrl_c_handler(waker);
        let stop_check = Arc::clone(&stop_flag);
        let waiter = Box::new(move |dur: Duration| {
            if stop_check.load(Ordering::SeqCst) {
                return false;
            }
            match timer.wait(dur) {
                Ok(TimerWake::Elapsed) => !stop_check.load(Ordering::SeqCst),
                Ok(TimerWake::Woken) | Err(_) => false,
            }
        });
        (stop_flag, waiter)
    } else {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_check = Arc::clone(&stop_flag);
        let waiter = Box::new(move |dur: Duration| {
            std::thread::sleep(dur);
            !stop_check.load(Ordering::SeqCst)
        });
        (stop_flag, waiter)
    }
}

fn run_headless_json(
    source: &mut dyn SnapshotSource,
    options: HeadlessJsonOptions,
    query: &HeadlessQuery,
    compiled_filter: &QueryFilter,
) -> ExitCode {
    let (snapshot, sample_window_ms) =
        match collect_headless_snapshot(source, options, std::thread::sleep) {
            Ok(result) => result,
            Err(err) => {
                emit_error(
                    true,
                    options.pretty,
                    "collector_error",
                    &format!("failed to collect telemetry snapshot: {err}"),
                );
                return ExitCode::FAILURE;
            }
        };

    let envelope = JsonSnapshotEnvelope::from_snapshot_with_options(
        snapshot,
        env!("CARGO_PKG_VERSION"),
        sample_window_ms,
        options.sections,
        query,
        compiled_filter,
        options.diagnose,
    );

    if let Err(err) = write_json_envelope(&mut io::stdout().lock(), &envelope, options.pretty) {
        if err.kind() == io::ErrorKind::BrokenPipe {
            return ExitCode::SUCCESS;
        }
        emit_error(
            true,
            options.pretty,
            "io_error",
            &format!("failed to write JSON output: {err}"),
        );
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run_headless_stream(
    source: &mut dyn SnapshotSource,
    options: HeadlessStreamOptions,
    ctx: HeadlessContext<'_>,
) -> ExitCode {
    let (stop_flag, mut waiter) = setup_interruptible_wait();
    let mut stdout = UnbufferedStdout;
    match stream_headless_snapshots(source, options, ctx, &stop_flag, &mut stdout, &mut waiter) {
        Ok(_) => ExitCode::SUCCESS,
        Err(AppError::Io(err)) => {
            emit_error(
                true,
                false,
                "io_error",
                &format!("failed to write streaming JSON output: {err}"),
            );
            ExitCode::FAILURE
        }
        Err(err) => {
            emit_error(
                true,
                false,
                "collector_error",
                &format!("failed while streaming JSON telemetry: {err}"),
            );
            ExitCode::FAILURE
        }
    }
}

fn run_headless_summary(
    source: &mut dyn SnapshotSource,
    options: HeadlessSummaryOptions,
    ctx: HeadlessContext<'_>,
) -> ExitCode {
    let (stop_flag, mut waiter) = setup_interruptible_wait();
    let summary = match collect_headless_summary(source, options, ctx, &stop_flag, &mut waiter) {
        Ok(summary) => summary,
        Err(err) => {
            emit_error(
                true,
                options.pretty,
                "collector_error",
                &format!("failed while collecting summary window: {err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    let stopped_during_collection =
        stop_flag.load(Ordering::SeqCst) || btop_sys::headless_signal_received();
    if summary.sample_count == 0 && stopped_during_collection {
        return ExitCode::SUCCESS;
    }

    // When a termination signal interrupted collection after at least one sample was captured,
    // emit the partial summary via `BoundedStdout` (completes immediately on normal stdout, but
    // bounds wait time on a stalled full Unix pipe so the CLI never hangs). Otherwise use the
    // interruptible writer so a blocked stdout pipe stops promptly on signal while refusing to
    // exit 0 if partial JSON bytes were already emitted.
    let write_res: Result<(), InterruptibleWriteError> = if stopped_during_collection {
        let mut bounded = BoundedStdout::new(Duration::from_millis(250));
        write_json_summary(&mut bounded, &summary, options.pretty)
            .map_err(InterruptibleWriteError::Io)
    } else {
        let mut stdout = UnbufferedStdout;
        write_json_summary_interruptible(&mut stdout, &summary, options.pretty, &stop_flag)
    };
    match write_res {
        Ok(()) | Err(InterruptibleWriteError::InterruptedBeforeWrite) => ExitCode::SUCCESS,
        Err(InterruptibleWriteError::Io(err)) if err.kind() == io::ErrorKind::BrokenPipe => {
            ExitCode::SUCCESS
        }
        Err(InterruptibleWriteError::Io(err)) => {
            emit_error(
                true,
                options.pretty,
                "io_error",
                &format!("failed to write JSON summary output: {err}"),
            );
            ExitCode::FAILURE
        }
    }
}
