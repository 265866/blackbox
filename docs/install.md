# Install blackbox

Read this page to put blackbox on your machine and start its service. It shows how to install a
release or build from source, how to set up and remove the service, and how to update.

blackbox runs on Windows 10 and 11 on x86-64. It needs no driver. Its service needs an
administrator to install it. For CPU temperatures, Intel limit reasons, core voltages and
[direct motherboard readings](usage.md#motherboard-sensors), install the optional PawnIO driver
as [Use blackbox](usage.md#cpu-registers-through-pawnio) shows.

```powershell
winget install namazso.PawnIO
```

Each [release](https://github.com/265866/blackbox/releases) has one archive per
platform:

- Windows on x86-64: `blackbox-<version>-x86_64-pc-windows-msvc.zip`

## Install a release

1. Download the archive for your platform and `SHA256SUMS` from the release.
2. Check the download as [Verify a release](verifying-releases.md) shows.
3. Unpack the archive, move `blackbox.exe` to a directory of your choice, such as
   `%LOCALAPPDATA%\Programs\blackbox`, and add that directory to your `PATH`. `blackbox install`
   copies it to where the service runs it from, so this copy is only for the commands. The
   archive's `README.md` opens with a line that links to the repository at the release's tag,
   where its links and images work.

## Build from source

You need [Rust](https://rustup.rs/) and the
[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the
"Desktop development with C++" workload.

```powershell
cargo install --locked --git https://github.com/265866/blackbox blackbox
```

## Start the service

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

1. From an elevated prompt, run `blackbox uninstall`. The ring and the incident database stay.
2. Replace your `blackbox.exe` with the new release.
3. Run `blackbox install` again, which copies the new version for the service.

A release that changes the ring's format says so in [CHANGELOG.md](../CHANGELOG.md). The new
version then refuses the old `ring.bin` with an error that names it; move it away to keep it, or
delete it. A new version upgrades `blackbox.db` to its schema when the service starts, and an
older version then refuses it, so going back means moving it away.

## Remove

1. From an elevated prompt, run `blackbox uninstall`. It stops and removes the service, its
   event log source and `%ProgramFiles%\blackbox`.
2. If you ran `blackbox doctor --fix`, run `blackbox doctor --undo` first to put back the dump
   settings it changed.
3. Delete `%ProgramData%\blackbox`, which holds the ring, the incident database, the crash archive,
   the symbol cache and the log, and your `blackbox.exe`.
