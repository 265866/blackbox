# blackbox

[![CI](https://github.com/265866/blackbox/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/265866/blackbox/actions/workflows/ci.yml?query=branch%3Amain)
[![Latest release](https://img.shields.io/github/v/release/265866/blackbox)](https://github.com/265866/blackbox/releases/latest)

Records hardware sensors and Windows crash evidence in the background, so you can see what happened
before a crash, freeze or sudden shutdown.

blackbox is for people whose Windows PC crashes, freezes, reboots or loses power without a clear
cause. It runs as a service that samples fast counters every 100 ms and records CPU power and
clocks, GPU readings, disk latency, NVMe health and available motherboard sensors in a 32 MiB ring that
survives a crash or a power cut. It also reads the event log as it runs, so after the next boot
`blackbox incidents` says how the machine went down (a blue screen, a freeze, a held power
button, a sudden reset) and `blackbox show` gives the evidence, what changed on the machine since
the last incident, and the seconds of sensor data before it.

Sensor monitors show the present, and a log written the usual way waits in the Windows file
cache for a second or more, which a crash or power loss empties. blackbox writes each quarter
second straight to the drive, and every block carries a checksum, so after a power loss it keeps
everything up to the last whole write. The optional PawnIO driver adds CPU and motherboard
readings. Sensor availability depends on the hardware. It analyzes dumps only with WinDbg installed. It
names what Windows recorded but doesn't say what caused it. It runs only on Windows on x86-64 and
keeps recordings and crash evidence on this machine. The debugger requests symbols from
Microsoft. [Update checks](docs/install.md#update) contact GitHub and send the blackbox version.

- **Watch live readings and explore earlier crashes.** Run `blackbox` in a terminal. Filter
  sensors, pause the display, or step through samples saved with an incident. The optional
  [tray icon](docs/usage.md#use-the-tray-icon) opens the dashboard from the taskbar.
- **Records in the background.** The `blackbox` service starts with Windows and records into
  `%ProgramData%\blackbox`, using about half a percent of one CPU core. See
  [Use blackbox](docs/usage.md#record-in-the-background).
- **Survives crashes and power loss.** Samples are committed with write-through every 250 ms,
  and the ring keeps about the last 34 minutes. See [Design](docs/design.md#the-ring).
- **Says how the machine went down.** `blackbox incidents` lists each unexpected end of Windows
  as a bug check with or without its dump, a held power button, a thermal shutdown, a freeze
  followed by a reset, or a sudden reset or power loss, decided from what Windows logged and the
  gap since the recorder's last sample, and the failures Windows survived, such as corrected
  hardware errors and GPU resets, each storm counted as one. See
  [Use blackbox](docs/usage.md#find-out-what-went-wrong).
- **Tells a clean stop from a crash.** `blackbox status` reports whether the recorder wrote its
  clean-shutdown marker, and when its last sample was taken.
- **Shows what led up to it.** `blackbox tail` prints any channel as a table, and each value can
  show how long ago it last changed. See [Use blackbox](docs/usage.md#read-the-ring-after-a-crash).
- **Decodes what Windows recorded.** `blackbox decode` reads WHEA hardware errors, bug checks
  and unexpected restarts from the System log, decodes each record field by field, and prints a
  fingerprint to search for, such as `BSOD 0x1A MEMORY_MANAGEMENT 0x9696`. See
  [Use blackbox](docs/usage.md#decode-what-windows-recorded).
- **Keeps and analyzes the dumps.** The service copies new small dumps, live kernel dumps and
  kernel error reports into its own archive before Windows overwrites them, and runs the
  debugger's `!analyze -v` on each dump for its failure bucket and faulting module. See
  [Use blackbox](docs/usage.md#keep-and-analyze-the-dumps).
- **Checks that a crash will leave evidence.** `blackbox doctor` checks the dump settings, the
  room a dump has, whether the last dump was written in full, the crash key, service and
  debugger, prints the fix for each problem, and `--fix` applies the dump settings it recommends.
  See [Use blackbox](docs/usage.md#check-that-a-crash-leaves-evidence).
- **Checks motherboard sensors.** Run `blackbox doctor --probe` to see which voltages,
  temperatures and fan speeds the board exposes. Direct readings use PawnIO. Blackbox can also
  record values shared by HWiNFO. See [Motherboard sensors](docs/usage.md#motherboard-sensors).
- **Works without an extra driver.** Windows performance counters, NVIDIA's NVML, the display
  kernel and the NVMe health log also work without elevation.

[![The blackbox terminal dashboard shows recent sensor readings and a graph for the selected channel](docs/dashboard.png)](docs/usage.md#use-the-dashboard)

<details>
<summary>Sample output from <code>blackbox tail --seconds 1</code></summary>

The recorder ran for a minute on an i9-9900K with an RTX 3060 Ti.

```text
time          sampler.interval  cpu.package.power  cpu.frequency  cpu.utility  gpu0.temperature  gpu0.power  gpu0.clock.graphics  nvme0.temperature
UTC-08:00                   ms                  W            MHz            %                 C           W                  MHz                  C
15:53:01.990            100.19               39.4           4769         10.2              42.0        18.8                  210               40.0
15:53:02.090            100.20               37.8           4797         10.1              42.0        18.8                  210               40.0
15:53:02.190            100.10               50.1           4777         18.9              42.0        18.8                  210               40.0
15:53:02.290            100.40               50.5           4730         16.2              42.0        18.8                  210               40.0
15:53:02.391            100.40               41.8           4699          9.9              42.0        18.8                  210               40.0
15:53:02.491            100.19               35.2           4770         10.1              42.0        18.8                  210               40.0
15:53:02.591            100.07               41.3           4794         10.3              42.0        18.7                  210               40.0
15:53:02.692            100.48               44.1           4726         12.7              42.0        18.7                  210               40.0
15:53:02.792            100.05               87.4           4697         40.1              42.0        18.7                  210               40.0
15:53:02.892            100.25              123.9           4681         84.0              42.0        18.7                  210               40.0
```

</details>

## Quick start

You need Windows 10 or 11 on x86-64, and PowerShell. Releases aren't signed yet, so Windows
SmartScreen may warn when you first run `blackbox.exe`; [Install](docs/install.md) shows how to
check a download.

1. Download the x64 setup EXE from [Releases](https://github.com/265866/blackbox/releases/latest)
   and [verify the download](docs/verifying-releases.md). A portable ZIP is also available.
2. Run setup and leave **Install and start the background recorder** checked. Setup asks for
   administrator access and adds `%ProgramFiles%\blackbox\bin` to the system `PATH`.
   Clear the checkbox to install the terminal tools without the service.
3. Open the dashboard in a new terminal. If you installed the service, look for **Recording**.

   ```powershell
   blackbox
   ```

   Press Tab to move down the sidebar or Shift+Tab to move up. Press `?` for shortcuts and `q` to quit.
   For a single report, run `blackbox status`. Add `--all` for the complete channel list.

4. Print the last 5 seconds:

   ```powershell
   blackbox tail
   ```

5. List what went wrong before, from the event log the service read when it started:

   ```powershell
   blackbox incidents --since 60
   ```

To try it without installing the service or elevating, record in the foreground into a
directory of your own and stop with Ctrl+C:

```powershell
blackbox --data-dir "$env:LOCALAPPDATA\blackbox" run
```

If you enabled the tray icon at sign-in, run `blackbox tray disable` before removal.
Remove blackbox from **Settings > Apps > Installed apps**. Your recordings stay in
`%ProgramData%\blackbox`. See [Remove](docs/install.md#remove) for the portable version.

## Documentation

- [Install](docs/install.md): each release's files, and installing one or building from source.
- [Use blackbox](docs/usage.md): record, check the recorder, find out how the machine went down, read the samples before it, and decode what Windows recorded.
- [Verify a release](docs/verifying-releases.md): check that a download came from this repository.
- [Design](docs/design.md): the goals, the architecture, and the decisions behind them.
- [Stability](docs/stability.md): what a release can change, and what to read before you upgrade.
- [Contributing](CONTRIBUTING.md): set up, run the checks, and send a change.
- [Security policy](SECURITY.md): how to report a vulnerability.
- [Changelog](CHANGELOG.md): what changed in each release.

## License

Released under either the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at
your option.

Each release archive holds `THIRD-PARTY-LICENSES.html`, the licenses of the crates it is built
with.
