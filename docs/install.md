# Install blackbox

Read this page to put blackbox on your machine and start its service. It shows how to install a
release or build from source, how to set up and remove the service, and how to update.

blackbox runs on Windows 10 and 11 on x86-64. Setup and the Windows service require
administrator rights. For CPU temperatures, Intel limit reasons, core voltages and
[direct motherboard readings](usage.md#motherboard-sensors), install the optional PawnIO driver
as [Use blackbox](usage.md#cpu-registers-through-pawnio) shows.

```powershell
winget install namazso.PawnIO
```

## Install a release

1. Download `blackbox-<version>-x64-setup.exe` and `SHA256SUMS` from the
   [release](https://github.com/265866/blackbox/releases/latest).
2. [Verify the download](verifying-releases.md). The installer is unsigned, so Windows
   SmartScreen may display a warning.
3. Run setup. It puts `blackbox.exe` in `%ProgramFiles%\blackbox\bin` and adds that directory
   to the system `PATH` for all users.
4. Leave **Install and start the background recorder** checked to record at startup.
   Clear it to install the terminal tools without the service. Setup leaves crash settings and
   drivers alone.
5. Open a new terminal and run `blackbox --version`. If you selected the recorder,
   run `blackbox status` and `blackbox doctor`. If the terminal still uses an old PATH,
   close all terminal windows and reopen Terminal from Start. Use `where.exe blackbox`
   to check for an earlier portable copy.

For unattended installation from an administrator terminal, pass
`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`. Add `/TASKS="!recorder"` for the
CLI alone or `/TASKS="recorder"` to select the recorder explicitly. Exit code 10 means the
CLI was installed but setup could not finish configuring PATH or the recorder. Use
`/LOG="setup.log"` to capture details.

### Portable ZIP

For a portable copy, download `blackbox-<version>-x86_64-pc-windows-msvc.zip` and
`SHA256SUMS`. Verify the download and unpack it. Keep `blackbox.exe` in a directory of your
choice, such as `%LOCALAPPDATA%\Programs\blackbox`. You can add that folder to your own
`PATH` or run `.\blackbox.exe` from there. The ZIP makes no system changes.

## Build from source

You need [Rust](https://rustup.rs/) and the
[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the
"Desktop development with C++" workload.

```powershell
cargo install --locked --git https://github.com/265866/blackbox blackbox
```

## Start the service

If setup already started the recorder, skip to step 3. These steps also work with the ZIP.

1. Open Terminal with **Run as administrator**.
2. Run:

   ```powershell
   blackbox install
   ```

   It creates `%ProgramData%\blackbox`, writable only by SYSTEM and Administrators, copies the
   program to `%ProgramFiles%\blackbox\blackbox.exe`, which only administrators can change,
   registers that copy as the `blackbox` service to start with Windows, and starts it. The
   service never runs the file you started `install` from, which a user could replace.

3. Check it from any prompt:

   ```powershell
   blackbox status
   ```

4. Check that a crash will leave evidence:

   ```powershell
   blackbox doctor
   ```

   It checks the crash dump settings, the page file, the crash key, the service, the recorder and
   the debugger, and prints the fix for each `WARN` and `FAIL`. Run `blackbox doctor --fix` from
   the elevated prompt to apply the dump settings it recommends, then restart Windows.
   [Use blackbox](usage.md#check-that-a-crash-leaves-evidence) explains each check.

5. For dumps to be analyzed, install WinDbg, which provides the debugger `cdb.exe`:

   ```powershell
   winget install Microsoft.WinDbg
   ```

   blackbox doesn't install it. Without it, the service still archives each dump.

From a prompt that isn't elevated, `blackbox install` stops with an error that asks for an
elevated prompt; it doesn't ask Windows to elevate it.

## Update

Run `blackbox update` to check GitHub for the latest stable release. The request includes the
blackbox version. Recordings and crash evidence stay on your PC.

For a setup installation, run `blackbox update install` to download a newer installer, verify
its [attestation](verifying-releases.md#check-the-attestation), and start setup. The updater
closes your dashboard and tray. Windows may ask for administrator approval. Setup replaces
the recorder if it manages one. If you have no service, the update leaves it uninstalled.
After setup finishes, reopen `blackbox` and run `blackbox tray` if you want the icon back.

### Choose when to check

Run `blackbox update policy` to see the policy for your Windows account. Set it in
`blackbox tui --tab settings` or choose a command below.

| Command | What happens when the dashboard or tray starts |
| --- | --- |
| `blackbox update policy off` | Skip automatic checks. This is the default for a portable copy. Manual checks still work. |
| `blackbox update policy notify` | Show a notice for a newer release. This is the setup default. The result stays in the cache for 24 hours. |
| `blackbox update policy auto` | Check for a newer release and run verified setup if one is available. This requires a setup installation. |

With `notify` or `auto`, a tray that stays open also checks daily. Those checks only notify.
The service and commands such as `blackbox status` never check for updates. If your account
uses `auto`, a portable copy treats it as `notify`.

### Update manually

If you installed the service manually, the updater leaves it alone. To update with setup,
run the new setup EXE. Keep the recorder selected to update the service. Clearing the box
removes a recorder managed by setup. An existing manual service at the standard path becomes
managed by setup when you select the recorder. Recordings stay in `%ProgramData%\blackbox`.

For a portable installation with a service, use these steps.

1. From an elevated prompt, run `blackbox uninstall`. The ring and the incident database stay.
2. Replace your `blackbox.exe` with the new release.
3. Run `blackbox install` again, which copies the new version for the service.

A release that changes the ring's format says so in [CHANGELOG.md](../CHANGELOG.md). The new
version then refuses the old `ring.bin` with an error that names it; move it away to keep it, or
delete it. A new version upgrades `blackbox.db` to its schema when the service starts, and an
older version then refuses it, so going back means moving it away.

## Remove

Close any open dashboard. If you enabled the icon at sign-in, run `blackbox tray disable`
before removing the program. Otherwise, use `blackbox tray stop` to quit the tray.

If you want to reverse changes made by `blackbox doctor --fix`, run
`blackbox doctor --undo` as administrator before uninstalling.

For setup installations, remove **blackbox** from **Settings > Apps > Installed apps**
(**Apps & features** on Windows 10). The uninstaller removes the CLI, its shortcuts, the
recorder it installed and the PATH entry it added. A pre-existing PATH entry stays.

For a service you installed manually, run `blackbox uninstall` as administrator before removing
the CLI. This command removes the service copy and event source. Delete your portable copy and
remove its PATH entry if you added one.

Both methods keep `%ProgramData%\blackbox`. Delete that directory only if you also want to
discard the recordings, incidents, configuration and archived dumps.
