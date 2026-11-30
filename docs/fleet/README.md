# Tailscale Fleet setup

Monitor Windows 11, Ubuntu, Arch/Omarchy, and Apple Silicon macOS machines from one terminal with zero central server, zero database, and zero root or Administrator privileges during normal operation.

Each host runs a tiny read-only `Agent` (`btop agent` on Windows or `btop-fleet agent` on Linux and macOS) bound strictly to its Tailscale IP (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`, default TCP `9127`). Any machine on the same tailnet pulls rolling `NodeSample` history on demand with `btop fleet` or `btop-fleet fleet`.

## 1. Install the binary

Prebuilt binaries with `agent` and `fleet` subcommands begin with `v0.3.0` on [GitHub Releases](https://github.com/hemsoft-dev/btop-windows/releases) (`v0.2.0` predates Fleet mode).

### Windows 11 x64 (`btop.exe`)

From `v0.3.0+` on GitHub Releases:

```powershell
irm https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.ps1 | iex
```

To install from `main` before `v0.3.0` is tagged (requires Rust), build `btop.exe`, copy it into `%LOCALAPPDATA%\Programs\btop\btop.exe`, and add that directory to your User `PATH`:

```powershell
git clone https://github.com/hemsoft-dev/btop-windows.git
cd btop-windows
cargo build --release -p btop-windows
$installDir = "$env:LOCALAPPDATA\Programs\btop"
New-Item -ItemType Directory -Path $installDir -Force | Out-Null
Copy-Item .\target\release\btop.exe (Join-Path $installDir 'btop.exe')
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not (($userPath -split ';') -contains $installDir)) {
  [Environment]::SetEnvironmentVariable('Path', "$userPath;$installDir".TrimStart(';'), 'User')
}
$env:Path = "$installDir;$env:Path"
```

### Linux x64/ARM64 (Ubuntu, Omarchy) and Apple Silicon macOS (`btop-fleet`)

From `v0.3.0+` on GitHub Releases:

```sh
curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh
```

To install from `main` directly into `~/.local/bin/btop-fleet` before `v0.3.0` is tagged (requires Rust; matches the `~/.local/bin/btop-fleet` path used by the autostart templates below):

```sh
cargo install --git https://github.com/hemsoft-dev/btop-windows.git btop-fleet-cli --root "$HOME/.local"
```

Both release installers verify the archive against `SHA256SUMS.txt` before extracting. Add `~/.local/bin` to your shell `PATH` on Unix if needed.

## 2. Enable unprivileged user-login autostart

### Linux (Ubuntu and Arch/Omarchy, `systemd --user`)

Copy [btop-fleet-agent.service](btop-fleet-agent.service) into your `systemd --user` unit directory (`${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user`) and enable it without `sudo`:

```sh
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$unit_dir"
tmp_unit="$(mktemp "${TMPDIR:-/tmp}/btop-fleet-agent.service.XXXXXX")"
if curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/docs/fleet/btop-fleet-agent.service -o "$tmp_unit"; then
  mv -f "$tmp_unit" "$unit_dir/btop-fleet-agent.service" &&
  systemctl --user daemon-reload &&
  systemctl --user enable --now btop-fleet-agent.service &&
  systemctl --user status btop-fleet-agent.service
else
  rm -f "$tmp_unit"
fi
```

For headless servers that reboot without an interactive login session, enable user lingering once:

```sh
loginctl enable-linger "$USER"
```

To remove the user service later:

```sh
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
systemctl --user disable --now btop-fleet-agent.service
rm -f "$unit_dir/btop-fleet-agent.service"
systemctl --user daemon-reload
```

### Apple Silicon macOS (`launchd` user LaunchAgent)

Download [dev.hemsoft.btop-fleet-agent.plist](dev.hemsoft.btop-fleet-agent.plist), set the executable path with macOS `/usr/libexec/PlistBuddy` (`launchd` does not expand `~`, and `PlistBuddy` safely XML-escapes special characters such as `&` in `$HOME`), and bootstrap it into your user GUI domain (the template omits `StandardOutPath`/`StandardErrorPath` so disconnected Macs do not accumulate unbounded log files on disk):

```sh
mkdir -p ~/Library/LaunchAgents
plist="$HOME/Library/LaunchAgents/dev.hemsoft.btop-fleet-agent.plist"
tmp_plist="$(mktemp "${TMPDIR:-/tmp}/dev.hemsoft.btop-fleet-agent.plist.XXXXXX")"
if curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/docs/fleet/dev.hemsoft.btop-fleet-agent.plist -o "$tmp_plist" &&
   /usr/libexec/PlistBuddy -c "Set :ProgramArguments:0 ${HOME}/.local/bin/btop-fleet" "$tmp_plist" &&
   plutil -lint "$tmp_plist"; then
  mv -f "$tmp_plist" "$plist" &&
  (launchctl bootout "gui/$(id -u)" "$plist" 2>/dev/null || true) &&
  launchctl bootstrap "gui/$(id -u)" "$plist" &&
  launchctl print "gui/$(id -u)/dev.hemsoft.btop-fleet-agent"
else
  rm -f "$tmp_plist"
fi
```

To remove the LaunchAgent later:

```sh
launchctl bootout "gui/$(id -u)" ~/Library/LaunchAgents/dev.hemsoft.btop-fleet-agent.plist 2>/dev/null || true
rm -f ~/Library/LaunchAgents/dev.hemsoft.btop-fleet-agent.plist
```

### Windows 11 x64 (user Scheduled Task + Tailscale firewall rule)

Register the unprivileged logon Scheduled Task using [register-windows-agent-task.ps1](register-windows-agent-task.ps1) in a normal (non-Administrator) PowerShell window:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/docs/fleet/register-windows-agent-task.ps1))) -StartNow
```

From a local clone, run `.\docs\fleet\register-windows-agent-task.ps1 -StartNow`. To unregister it later:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/docs/fleet/register-windows-agent-task.ps1))) -Unregister
```

Normal Agent operation requires zero Administrator privileges. However, Windows Defender Firewall blocks unsolicited inbound TCP connections by default. Run this single command once in an **Administrator** PowerShell prompt to allow inbound TCP port `9127` strictly for `btop.exe` on the `Tailscale` adapter between Tailscale IPv4 (`100.64.0.0/10`) and Tailscale IPv6 (`fd7a:115c:a1e0::/48`) addresses (if elevating under a different Administrator account, replace `$env:LOCALAPPDATA\Programs\btop\btop.exe` with the full path printed by `register-windows-agent-task.ps1`):

```powershell
New-NetFirewallRule -DisplayName "btop Fleet Agent (Tailscale)" -Direction Inbound -Action Allow -Protocol TCP -LocalPort 9127 -Program "$env:LOCALAPPDATA\Programs\btop\btop.exe" -InterfaceAlias "Tailscale" -LocalAddress "100.64.0.0/10","fd7a:115c:a1e0::/48" -RemoteAddress "100.64.0.0/10","fd7a:115c:a1e0::/48" -Profile Any
```

To remove the firewall rule later (Administrator PowerShell):

```powershell
Remove-NetFirewallRule -DisplayName "btop Fleet Agent (Tailscale)"
```

## 3. Configure `fleet_nodes` and open Fleet View

Add your tailnet hostnames (MagicDNS) or Tailscale IPs to `btop.conf`:

- Windows: `%APPDATA%\btop\btop.conf` (or portable `btop.conf` next to `btop.exe`)
- Linux and macOS: `~/.config/btop-fleet/btop.conf` (or `$XDG_CONFIG_HOME/btop-fleet/btop.conf`)

```ini
fleet_nodes = "home,mini,air"
```

Note: on Linux hosts whose `/etc/hosts` maps the bare local hostname to `127.0.1.1`, use the host's Tailscale IP (`100.x.y.z`) or MagicDNS FQDN (`mini.<tailnet>.ts.net`) when polling the local machine from itself. Wrap IPv6 literals in brackets (for example `[fd7a:115c:a1e0::1]` or `[fd7a:115c:a1e0::1]:9127`); `agent` binds the host's Tailscale IPv4 address by default when both IPv4 and IPv6 are present unless `--bind '[fd7a:...]:9127'` is set.

Open Fleet View directly or press `Tab` from the local TUI whenever `fleet_nodes` is configured:

```sh
# Windows
btop fleet
btop fleet --nodes home,mini,air --json --diagnose

# Linux / macOS
btop-fleet fleet
btop-fleet fleet --nodes home,mini,air --json --diagnose
```

Fleet View keys: `Up`/`Down` or `k`/`j` (plus mouse click/scroll) select a Node to inspect its rolling 10-minute CPU, RAM, Disk I/O, and Net I/O graphs, `PageUp`/`PageDown` and `Home`/`g` / `End`/`G` jump through Nodes, `Tab` or `Esc` returns to the local TUI (when toggled from local view), `Ctrl+L` redraws, and `q` quits.

## Security model

- **Tailscale-only bind.** `agent` auto-detects the local Tailscale interface address (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`) and refuses `0.0.0.0` or `::`. Pass `--bind 127.0.0.1:9127` for loopback-only testing.
- **Read-only endpoint.** Only `GET /v1/samples` (with optional `?since_ms=<cursor>`) exists. No process lists, usernames, command lines, or full `Snapshot` structs cross the wire, and Fleet View never supports remote kill, service control, or command execution.
- **In-memory Ring.** Samples stay in RAM (default 5-second cadence, 10-minute retention = 120 samples). Restarting the Agent clears history cleanly with zero disk files.
