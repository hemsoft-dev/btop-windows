# btop-windows

[![Release](https://img.shields.io/github/v/release/hemsoft-dev/btop-windows?sort=semver)](https://github.com/hemsoft-dev/btop-windows/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/hemsoft-dev/btop-windows/ci.yml?branch=main&label=CI)](https://github.com/hemsoft-dev/btop-windows/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/hemsoft-dev/btop-windows)](LICENSE)
[![Platforms](https://img.shields.io/badge/Windows_11_x64_%7C_Linux_musl_%7C_macOS_arm64-0078D4)](AGENTS.md)
[![Kernel Drivers](https://img.shields.io/badge/kernel_drivers-0-2ea44f)](#why-btop-windows)

**Zero kernel drivers. Zero `vc_redist`. Native Windows 11 x64 (`btop.exe`), static Linux musl and Apple Silicon macOS (`btop-fleet`), and read-only Tailscale Fleet View.**

`btop-windows` is a terminal resource monitor written in Rust. On Windows 11 x64 it ships as a single static-CRT `btop.exe` with [btop++](https://github.com/aristocratos/btop) (v1.4.8) panels, 24-bit TrueColor themes, multi-GPU telemetry, Windows Services controls, and a headless `--json` / `--diagnose` CLI. On Linux x64/ARM64 (Ubuntu, Arch/Omarchy) and Apple Silicon macOS it ships as `btop-fleet`, sharing the same renderer, config, headless JSON CLI, and pull-based Tailscale Fleet monitoring.

![btop-windows running in Windows Terminal showing hybrid 8P+8E CPU, dual NVIDIA RTX 5090 and AMD Radeon GPU telemetry, memory, disks, network, and processes](docs/assets/btop-windows-hero.png)

## Quick install

### Windows 11 x64 (`btop.exe`)

Install `btop.exe` into `%LOCALAPPDATA%\Programs\btop`, verify its SHA-256 checksum, and add `btop` to your User `PATH` with no Administrator prompt and no Visual C++ Redistributable:

```powershell
irm https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.ps1 | iex
```

Open **Windows Terminal** and run `btop`. To uninstall later:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.ps1))) -Uninstall
```

### Linux x64/ARM64 (Ubuntu, Omarchy) and Apple Silicon macOS (`btop-fleet`)

Install the self-contained `btop-fleet` binary (with all 10 bundled themes compiled in) into `~/.local/bin` with mandatory SHA-256 verification and no `sudo` (prebuilt Unix release archives start at `v0.3.0` on [GitHub Releases](https://github.com/hemsoft-dev/btop-windows/releases)):

```sh
curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh
```

To pin a `v0.3.0+` release tag or uninstall later (preserving `~/.config/btop-fleet`):

```sh
curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh -s -- --version v0.3.0
curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh -s -- --uninstall
```

Before `v0.3.0` is published on GitHub Releases, install directly into `~/.local/bin/btop-fleet` from `main` with Cargo:

```sh
cargo install --git https://github.com/hemsoft-dev/btop-windows.git btop-fleet-cli --root "$HOME/.local"
```

<details>
<summary>Manual archive install and SHA-256 verification</summary>

1. Download your platform archive and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/hemsoft-dev/btop-windows/releases):
   - Windows 11 x64: `btop-windows-<tag>-x86_64-windows.zip`
   - Linux x64 static musl: `btop-fleet-<tag>-x86_64-linux-musl.tar.gz`
   - Linux ARM64 static musl: `btop-fleet-<tag>-aarch64-linux-musl.tar.gz`
   - Apple Silicon macOS: `btop-fleet-<tag>-aarch64-macos.tar.gz`
2. Verify the SHA-256 checksum:

   ```powershell
   # Windows PowerShell
   Get-FileHash .\btop-windows-<tag>-x86_64-windows.zip -Algorithm SHA256
   Get-Content .\SHA256SUMS.txt
   ```

   ```sh
   # Linux
   sha256sum -c --ignore-missing SHA256SUMS.txt

   # macOS
   shasum -a 256 -c --ignore-missing SHA256SUMS.txt
   ```

3. Extract and run `btop.exe` (Windows) or `btop-fleet` (Linux/macOS).

</details>

## Tailscale Fleet View and Agent

Monitor Windows, Ubuntu, Arch/Omarchy, and Apple Silicon macOS machines from one terminal over Tailscale with zero central hub, zero database, and zero root or Administrator privileges for normal operation. The `agent` and `fleet` subcommands ship starting in `v0.3.0` on [GitHub Releases](https://github.com/hemsoft-dev/btop-windows/releases) (or when built from `main`; see the [Tailscale Fleet setup guide](docs/fleet/README.md) for pre-release source-build steps on Windows, Linux, and macOS).

Each host runs a read-only `Agent` (`btop agent` on Windows or `btop-fleet agent` on Linux and macOS) bound strictly to its Tailscale IP (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`, default TCP `9127`), keeping a rolling 10-minute `Ring` of compact `NodeSample` points in RAM. Any peer on the same tailnet pulls samples on demand through `Fleet View` or headless JSON. No process lists, usernames, command lines, or remote control actions ever cross the wire.

![Live multi-OS Fleet View across Windows 11 x64 (home), Ubuntu x64 (mini), and Apple Silicon macOS (franzs-macbook-air) over Tailscale](docs/assets/btop-fleet-view.png)

```sh
# 1. Start the read-only Agent on each Tailscale host (or enable user-login autostart)
btop agent             # Windows 11 x64
btop-fleet agent       # Linux / macOS

# 2. Configure fleet_nodes in btop.conf, or pass --nodes directly
btop fleet --nodes home,mini,franzs-macbook-air
btop-fleet fleet --nodes home,mini,franzs-macbook-air

# 3. Emit headless Fleet JSON with deterministic diagnostics, or inspect the Fleet schema
btop fleet --nodes home,mini,franzs-macbook-air --json --diagnose        # Windows 11 x64
btop-fleet fleet --nodes home,mini,franzs-macbook-air --json --diagnose  # Linux / macOS
btop --schema fleet                                                      # Windows 11 x64
btop-fleet --schema fleet                                                # Linux / macOS
```

See the [Tailscale Fleet setup guide](docs/fleet/README.md) for prebuilt `v0.3.0+` / source-build install steps, unprivileged user-login autostart templates (`systemd --user` on Ubuntu and Omarchy, `launchd` LaunchAgent on macOS, Windows user Scheduled Task), and the Tailscale-scoped Windows Defender Firewall inbound rule.

## Why btop-windows

- **Multi-GPU telemetry with zero kernel drivers.** Standard [btop4win](https://github.com/aristocratos/btop4win) has no GPU panels, and its LibreHardwareMonitor build loads `WinRing0`, which demands Administrator privileges and triggers Windows Defender and game anti-cheat (Vanguard, EAC). `btop-windows` renders dedicated multi-GPU boxes (`5`..`0`) across NVIDIA, AMD, and Intel using user-mode DXGI and WDDM PDH, plus automatic `System32\nvml.dll` enrichment on NVIDIA (temperature, watts, power limit, clocks, PCIe TX/RX, encoder/decoder) with no Admin prompt.
- **Built for scripts and AI agents.** Run `btop --json` (or `btop-fleet --json`) in any non-interactive shell or agent tool call to get single snapshots, rolled-up process trees, NDJSON streams, time-window `min`/`avg`/`p95`/`max` summaries (`--summary`), deterministic bottleneck diagnostics (`--diagnose`), live Fleet health (`fleet --json --diagnose`), and Draft 2020-12 JSON Schemas (`--schema`). Every subsystem returns an explicit `DataState` (`available`, `stale`, `warming_up`, `denied`, `unavailable`) instead of fabricating zeros when sensors or protected processes cannot be read.
- **Real Windows 11 workflows.** Toggle into a live Windows Services (`S`) view with Start/Stop controls and PID-joined CPU and memory columns. See hybrid P-core and E-core labels (`GetSystemCpuSetInformation`) and Task Manager utility percentages. Terminate runaway processes safely with `CreateTime` PID-reuse verification and `IsProcessCritical` protection.
- **Small, audited binaries.** Written in Rust (`#![forbid(unsafe_code)]` on `btop-model`, `btop-config`, `btop-ui`, and `btop-fleet`). Windows `btop.exe` links the MSVC CRT statically (`+crt-static`), locks DLL search to `LOAD_LIBRARY_SEARCH_SYSTEM32`, and imports only 11 inbox Windows system DLLs. Linux x64 and ARM64 `btop-fleet` binaries link static musl with zero `PT_INTERP` and zero `DT_NEEDED` shared libraries. macOS ARM64 links only Apple system libraries. All 10 Apache-2.0 TrueColor themes are compiled into each binary.
- **Deterministic record and replay.** Capture a live session with `btop --record trace.jsonl` and replay it in the TUI or through `--json --diagnose` on any OS with `--replay trace.jsonl`.

## Screenshots

### Windows Services (`S`) and split Disk I/O (`i`) in Tokyo Night

Inspect running and stopped Windows Services with live PID-linked memory and CPU usage, control Start/Stop when elevated, and switch the memory panel to split Read/Write Braille disk graphs.

![btop-windows in Tokyo Night theme showing Windows Services view with SCM Start/Stop controls and split Read/Write Disk I/O graphs](docs/assets/btop-services-tokyo-night.png)

### Process tree (`e`) and process detail overlay (`Enter`) in Dracula

Expand parent/child trees with cycle-free PID creation-time verification and open a live per-process CPU and private working-set detail drawer without leaving the process list.

![btop-windows in Dracula theme showing indented process tree and live rust-analyzer.exe process detail overlay](docs/assets/btop-proc-tree-dracula.png)

### Live theme switcher and Options menu (`o` / `F2`) in Gruvbox Dark v2

Browse all 10 embedded Apache-2.0 themes (plus custom `.theme` files) with instant live background preview and inline config editing.

![btop-windows in Gruvbox Dark v2 theme showing the Options overlay menu with live theme color swatch preview](docs/assets/btop-options-gruvbox.png)

## Comparison

| Capability | `btop-windows` | `btop4win` (v1.0.5) | Task Manager |
| --- | --- | --- | --- |
| Kernel drivers required | **None** | `WinRing0` (LHM build) | None |
| Multi-GPU panels without Admin | **Yes (DXGI + WDDM + NVML)** | No | GUI only |
| Hybrid P/E-core labels | **Yes** | No | No |
| Windows Services view + PID join | **Yes (`S`)** | No | Separate tab, no inline CPU/Mem |
| Guarded kill (`CreateTime` + critical check) | **Yes** | Basic | GUI only |
| Headless `--json`, `--summary`, `--diagnose`, `--schema` | **Yes** | No | No |
| Peer-to-peer Tailscale Fleet View (`fleet` / `agent`) | **Yes (Windows, Linux, macOS)** | No | No |
| Deterministic `--record` / `--replay` | **Yes** | No | No |
| Runtime dependencies | **0 (`+crt-static` / static musl)** | External CRT/build | Inbox GUI |
| Upstream `btop++` v1.4.8 UX & themes | **Yes (10 embedded)** | Frozen at v1.0.5 | N/A |

### Honest trade-offs

- **CPU die temperatures and motherboard fan RPMs on Windows.** Windows does not expose reliable Intel or AMD CPU die temperatures or motherboard fan sensors in user mode. Because `btop-windows` refuses to bundle `WinRing0`, CPU package temperature and motherboard fans report `unavailable` on most desktops.
- **Scoped Unix local collectors.** On Linux and macOS, `btop-fleet` collects core CPU, memory, disk, network, and process telemetry via `sysinfo`. Bespoke Linux/macOS GPU, service-manager (`systemd`/`launchd`), and CPU thermal sensor bindings render cleanly as `unavailable` in v1.
- **Focused platform targets.** Windows builds target English Windows 11 (23H2+) x64 in Windows Terminal; macOS builds target Apple Silicon (`aarch64-apple-darwin`); Linux builds target static musl x64 and ARM64. See [AGENTS.md](AGENTS.md) for the full scope list.

## Headless JSON CLI

Run `btop --json` (or `btop-fleet --json`) in PowerShell, Unix shells, CI pipelines, or AI agent tool calls to inspect live telemetry or replay recorded `.jsonl` traces without opening a TTY:

```powershell
# Fast single snapshot of CPU, memory, and GPUs (default 500ms live delta warmup)
btop --json --sections cpu,mem,gpus

# Nested process tree with rolled-up subtree CPU/memory, top 5 roots sorted by CPU
btop --json --sections procs --tree --sort cpu --top 5

# Inspect one PID with verified ancestors and descendants, or filter by !regex
btop --json --sections procs --tree --pid 4216
btop --json --sections procs --filter '!^(cargo|rustc)' --sort mem --top 10

# Filter running Windows Services with linked live process metadata
btop --json --sections services --services-state running --sample-ms 0

# Stream 5 live NDJSON snapshots (0 = stream until Ctrl+C or broken pipe)
btop --json --sections cpu,mem,gpus --count 5 --interval-ms 500

# Capture a 3-second spike summary (min/avg/p95/max + diagnostics)
btop --json --summary --window-ms 3000 --interval-ms 500 --include-series --diagnose

# Poll live Tailscale Fleet nodes and run Fleet diagnostics
btop fleet --nodes home,mini,franzs-macbook-air --json --diagnose

# Print the Draft 2020-12 JSON Schema (all, snapshot, summary, diagnose, error, fleet)
btop --schema
btop --schema fleet
```

<details>
<summary>Example output (abbreviated): <code>btop --json --summary --sections cpu,mem,gpus,procs --top 3 --diagnose</code></summary>

```json
{
  "schema_version": 1,
  "btop_version": "0.2.0",
  "window_ms": 4000,
  "sample_count": 3,
  "hostname": "WIN11-HYBRID16",
  "cpu": {
    "model_name": "Intel Core i9-14900K (8P+8E)",
    "logical_cores": 16,
    "total_busy_pct": { "count": 3, "min": 35.4, "avg": 35.83, "p95": 36.3, "max": 36.3 },
    "freq_mhz": { "count": 3, "min": 5300.0, "avg": 5400.0, "p95": 5500.0, "max": 5500.0 }
  },
  "gpus": [
    {
      "index": 0,
      "name": "NVIDIA GeForce RTX 5090",
      "vendor": "NVIDIA",
      "utilization_pct": { "count": 3, "min": 41.0, "avg": 45.0, "p95": 49.0, "max": 49.0 },
      "power_watts": { "count": 3, "min": 218.0, "avg": 227.5, "p95": 237.0, "max": 237.0 },
      "temp_celsius": { "count": 3, "min": 54.0, "avg": 55.0, "p95": 56.0, "max": 56.0 }
    }
  ],
  "diagnostics": {
    "overall_status": "warning",
    "checks_evaluated": [
      "cpu_saturation",
      "memory_low_available",
      "gpu_vram_pressure",
      "process_subtree_cpu_dominance"
    ],
    "skipped_checks": [
      {
        "check": "cpu_thermal_pressure",
        "category": "cpu",
        "reason": "CPU package temperature sensor unavailable"
      }
    ],
    "findings": [
      {
        "code": "process_subtree_cpu_dominance",
        "severity": "warning",
        "category": "process",
        "summary": "Process subtree rooted at explorer.exe (PID 2048) reached 84.2% p95 CPU in window",
        "evidence": {
          "metric": "process.subtree_cpu_pct.p95",
          "observed": 84.2,
          "threshold": 70.0,
          "unit": "percent",
          "entity": { "pid": 2048, "name": "explorer.exe" }
        }
      }
    ]
  }
}
```

</details>

Exit codes in `--json` mode:

- `0`: Completed cleanly (including `Ctrl+C` or broken pipe during streaming).
- `1`: Runtime error (config, replay file, collector, or stdout I/O), written as `{"schema_version":1,"error":{"code":...,"message":...}}` to stderr.
- `2`: CLI usage or validation error (`code: "cli_usage"` on stderr; plain stderr when `--json` is not active).

## Platform baseline

| Target | Binary | Linkage & dependencies | Local telemetry |
| --- | --- | --- | --- |
| Windows 11 (23H2+) x64 | `btop.exe` | `+crt-static`, 11 inbox Windows system DLLs, zero kernel drivers | Bespoke Win32/NT, DXGI + WDDM PDH, optional `System32\nvml.dll`, SCM Services |
| Linux x64 (`x86_64-unknown-linux-musl`) | `btop-fleet` | Static musl, zero `PT_INTERP`, zero `DT_NEEDED` | Core CPU, RAM, disks, network, processes (`sysinfo`), guarded POSIX signals |
| Linux ARM64 (`aarch64-unknown-linux-musl`) | `btop-fleet` | Static musl, zero `PT_INTERP`, zero `DT_NEEDED` | Core CPU, RAM, disks, network, processes (`sysinfo`), guarded POSIX signals |
| Apple Silicon macOS (`aarch64-apple-darwin`) | `btop-fleet` | Mach-O arm64, Apple system libraries only | Core CPU, RAM, disks, network, processes (`sysinfo`), guarded POSIX signals |

All targets require a UTF-8, 24-bit TrueColor terminal supporting Unicode Braille/Block glyphs (Windows Terminal on Windows; modern `crossterm`-compatible terminals on Linux and macOS).

## Everyday keys and configuration

- **Panels and presets.** `1`..`4` toggle CPU/MEM/NET/PROC, `5`..`0` toggle GPU boxes (Windows), `p`/`P` cycle layout presets, `d` toggles disks, `i` toggles Disk I/O mode, `Tab` toggles Fleet View when `fleet_nodes` is configured.
- **Fleet View.** `Up`/`Down` or `k`/`j` (plus mouse click/scroll) select a Node, `PageUp`/`PageDown` and `Home`/`g` / `End`/`G` scroll the Node list, `Tab` or `Esc` returns to local view (when toggled from the local TUI), `Ctrl+L` forces full redraw, `q` quits.
- **Processes and Services.** `e` tree view, `f` filter (`!` prefix for regex), `Enter` detail overlay, `u` pause, `F` follow, `t` graceful close (`SIGTERM` on Unix), `k` guarded terminate (`SIGKILL` on Unix), `N` priority class (Windows), `S` toggle Windows Services view (Windows).
- **Menus and themes.** `Esc` / `m` Main menu, `o` / `F2` Options (live `color_theme` switcher), `h` / `F1` Help, `Ctrl+L` force full redraw, `Ctrl+R` reload config, `q` quit. Mouse click and scroll hit-testing works out of the box, with optional `vim_keys`.
- **Config location.** Place `btop.conf` next to the binary for portable mode, or let `btop` / `btop-fleet` load and save `%APPDATA%\btop\btop.conf` (Windows) or `~/.config/btop-fleet/btop.conf` (`$XDG_CONFIG_HOME/btop-fleet/btop.conf` on Linux and macOS). Print a starter config with `btop --default-config`.
- **Custom themes.** Searched in `--themes-dir`, exe-adjacent `themes/`, user config `themes/` (`%APPDATA%\btop\themes` or `~/.config/btop-fleet/themes`), then the 10 embedded themes (`dracula`, `tokyo-night`, `gruvbox_dark_v2`, `nord`, `onedark`, `kanagawa-wave`, `solarized_dark`, `monokai`, `everforest-dark-medium`, `adwaita-dark`).

## Local development

```powershell
# Build (when needed) and launch btop.exe from the repo root (Windows)
.\run.ps1
.\run.ps1 -Build                  # Force a fresh release build
.\run.ps1 -Replay                 # Run against the dual-GPU replay fixture

# Build and run btop-fleet on Linux or macOS
cargo run -p btop-fleet-cli --bin btop-fleet

# Quality gates
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Workspace layout

```text
crates/
  btop-sys/       # Win32/NT FFI structs + compile-time layout assertions; guarded Unix signals
  btop-model/     # Platform-independent Snapshot, NodeSample, DataState, diagnostics, schemas (no unsafe)
  btop-config/    # btop.conf (incl. fleet_nodes) and .theme parsers, validation, defaults (no unsafe)
  btop-collect/   # Collector trait, pure delta math, Windows native & Unix sysinfo collectors
  btop-fleet/     # Read-only Tailscale Fleet Agent Ring, HTTP server, multi-node poller (no unsafe)
  btop-term/      # Grid, HitMap, VT diff encoder, InputSource, Windows VT & Unix crossterm backends
  btop-ui/        # Pure render(&Snapshot, ...) and render_fleet_frame(...) -> Grid (no unsafe)
apps/
  btop-windows/   # btop.exe CLI (clap), thread wiring, headless JSON mode, startup hardening
  btop-fleet/     # Cross-platform btop-fleet binary (non-colliding with upstream btop++)
docs/
  SPEC.md         # Full functional specification
  ARCHITECTURE.md # System architecture, telemetry matrix, test and CI plan
  PARITY.md       # Upstream btop v1.4.8 config, CLI, keybinding, and theme parity map
  fleet/          # Tailscale Fleet setup guide, systemd/launchd/Windows Task templates
  adr/            # Architecture Decision Records
```

## Documentation and contributing

- [Tailscale Fleet Setup Guide](docs/fleet/README.md)
- [Contributing Guide](CONTRIBUTING.md)
- [Domain Glossary](GLOSSARY.md)
- [Agent Instructions (AGENTS.md)](AGENTS.md) and [llms.txt](llms.txt)
- [Functional Specification](docs/SPEC.md)
- [System Architecture](docs/ARCHITECTURE.md)
- [Upstream Parity Matrix](docs/PARITY.md)
- [ADR-0001: Tech Stack, Renderer, and Telemetry Architecture](docs/adr/0001-tech-stack-and-renderer.md)
- [ADR-0002: Windows 11 x64 GPU Baseline API (DXGI + WDDM PDH)](docs/adr/0002-gpu-baseline-api.md)
- [ADR-0003: Cross-Platform Local TUI and `sysinfo` Capability Boundary](docs/adr/0003-cross-platform-local-tui.md)
- [ADR-0004: Pull-Based Tailscale Fleet Agent, `NodeSample` Contract, and Read-Only Boundary](docs/adr/0004-tailscale-fleet-architecture.md)

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) for upstream `aristocratos/btop` attribution.
