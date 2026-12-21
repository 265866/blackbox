# Use blackbox

This page is for someone who has blackbox installed and wants to record, check the recorder,
check that a crash will leave evidence, find out how the machine went down, read what the
hardware did before it, decode what Windows recorded about it, and analyze its dumps. It covers
every command and where the files live.
[Install](install.md) covers getting the program.

The commands are for PowerShell or Command Prompt.

Run `blackbox` in a terminal to open the dashboard. Use `blackbox --help` for the command list.
For a single report, run `blackbox status`. It shows the latest readings, the time since each
last changed, and a trend over up to 16 frames. Use `blackbox status --all` to see every channel.

The terminal adapts to the window width. Wide sample tables split into groups that repeat
the timestamp. Set `NO_COLOR` or use `--color never` for a monochrome terminal. Redirecting
output keeps the full plain reports and unsplit tables. Use `--color always` to capture the
terminal report. `decode --json` always writes plain JSON.

## Use the dashboard

Press Tab or Shift+Tab to move between views in the sidebar. On a narrow terminal,
the current view name replaces the sidebar. The number keys still jump to each view.

The dashboard reads an existing recording. If you have no samples yet, start the
[background recorder](#record-in-the-background) or [record in the foreground](#record-in-the-foreground).
For a recording in another directory, use `blackbox tui --data-dir .\capture`.

1. Press `1` for **Overview** or `2` for **Sensors**. Use the up and down arrows to choose a
   sensor. The graph shows up to 30 seconds from the latest session. Each graph uses its own
   scale. When several samples share a column, the graph shows their peak. A dot marks
   a column with no readings. Press `e` to expand the graph or restore the table.
2. Press `/`, type part of a channel name such as `gpu`, and press Enter. Press Esc to clear
   the filter. The equivalent report is `blackbox sensors --channel gpu`.
3. Press Space to pause the display. Recording continues. Step through samples with the left
   and right arrows. Hold Shift to move ten samples at a time. Press Space to resume.
4. Press `3` for **Incidents**, newest first. Use the arrow keys to preview an incident.
   Press `/` to search by number, class, summary, or fingerprint. For example,
   `blackbox incidents --filter WHEA` lists matching incidents at the command line.
   Press Enter for the evidence. If the recorder saved samples with channel names,
   press Enter again to explore the timeline. Press Esc to go back.
5. Press `4` for **Doctor**. Select a check to read its explanation. Press `r` to rerun the
   checks. On **Incidents**, `r` refreshes the incident list.
6. Press `5` for **Settings**. Each tray and update action shows the matching command.
   Choose an action with Enter. When asked, press `y` to confirm or any other key to cancel.

Press `?` for shortcuts or `q` to quit. Closing the dashboard
leaves the recorder running. To open a particular view, use `blackbox tui --tab incidents`.
The other tab names are `overview`, `sensors`, `doctor`, and `settings`.

## Use the tray icon

Run `blackbox tray` in a terminal without administrator rights. Hover over the icon in the
Windows notification area to see the recorder service state and any update notice.
Click the icon to open the dashboard. Right-click for **Diagnostics**, **Settings**, or
**Quit tray**. Quitting the tray leaves the service and your sign-in setting alone.

Run `blackbox tray enable` to show the icon now and at each sign-in for your Windows account.
Run `blackbox tray disable` to remove it and turn off sign-in startup. The service starts
with Windows independently of the tray.

## Record in the background

If you left the recorder checked in [setup](install.md#install-a-release), start at step 3.

1. Open Terminal with **Run as administrator**.
2. Register the service and start it:

   ```powershell
   blackbox install
   ```

   `install` copies the program to `%ProgramFiles%\blackbox\blackbox.exe`, where only
   administrators can change it, and registers that copy as the service. The service runs
   `blackbox service` as `LocalSystem`, starts with Windows, and restarts itself 5 seconds after
   a failure. It records into `%ProgramData%\blackbox`. A failure the service can't put in its
   own log goes to the Windows Application log, under the source `blackbox`.

3. Check that it records, from any prompt:

   ```powershell
   blackbox status
   ```

   Check that the recorder is running and the latest sample is less than a second old.

To stop and remove the service, run `blackbox uninstall` from an elevated prompt. It also
removes the copy in `%ProgramFiles%\blackbox` and the event log source. The ring, log and
incident database stay in `%ProgramData%\blackbox` until you delete the directory.

## Record in the foreground

`blackbox run` records until you press Ctrl+C, then writes its last samples and the
clean-shutdown marker. Without elevation, give it a directory of your own:

```powershell
blackbox --data-dir "$env:LOCALAPPDATA\blackbox" run
```

Add `--duration 60` to stop cleanly after 60 seconds of recording, counted once the sources
are open. Set `BLACKBOX_DATA_DIR` instead of
passing `--data-dir` to every command. Only one recorder can write a ring at a time; a second
one fails with `another blackbox recorder is already writing`.

`run` captures events the way the service does. An event log channel your account can't read is
left out, with a warning that names it, and the other channels and the sampling go on. The
System, Application and Kernel Plug and Play Device Management channels are readable without
elevation.

## Check that a crash leaves evidence

A blue screen leaves a dump only when Windows is set up to write one, and a freeze leaves one
only when you can trigger a crash from the keyboard. `blackbox doctor` checks both, and the rest
of what a crash needs to leave evidence. It needs no elevation and changes nothing.

1. Run the checks:

   ```powershell
   blackbox doctor
   ```

   The terminal shows failures and warnings first. Run `blackbox doctor --all` for
   explanations and manual fixes. Redirected output includes the full report.

   ```text
   WARN  Small dumps kept: 5 (MinidumpsCount)
         Windows deletes the oldest small dump past 5, so a run of crashes erases the dumps of the first ones. 50 is recommended.
         Fix: `blackbox doctor --fix`, or run `reg add "HKLM\SYSTEM\CurrentControlSet\Control\CrashControl" /v MinidumpsCount /t REG_DWORD /d 50 /f` elevated
   OK    Crash key: hold right Ctrl and press Backspace twice on USB keyboards (kbdhid, from crashdump)
   ```

2. To apply the dump settings it recommends, open Terminal with **Run as administrator** and
   run:

   ```powershell
   blackbox doctor --fix
   ```

   It prints each registry value it will set, with its value now, and asks `Apply these changes?
   [y/N]`. Add `--yes` to skip the question. Add `--crash-key` to also turn on the default crash
   key, right Ctrl + Scroll Lock twice, for USB and PS/2 keyboards, when no crash key is
   configured. It changes only the dump type, the number of small dumps kept,
   `AlwaysKeepMemoryDump`, the dedicated dump file and, with `--crash-key`, the crash key values
   below, and deletes nothing.

   To choose the crash key, name a combination after `--crash-key`: one or more keys to hold,
   then the key to press twice, joined by `+`:

   ```powershell
   blackbox doctor --fix --crash-key right-ctrl+backspace
   ```

   The keys to hold are `right-shift`, `right-ctrl`, `right-alt`, `left-shift`, `left-ctrl` and
   `left-alt`; with more than one, holding any of them works. The key pressed twice is named as
   the Crash key check names it, ignoring case, spaces, `-` and `_`, such as `scroll-lock`,
   `backspace`, `f12`, `page-down` or `sysrq`; it can't be one of the keys to hold. A named
   combination replaces whatever the USB and PS/2 keyboard drivers have: it sets `Dump1Keys` and
   `Dump2Key` under their `crashdump` keys, and sets `CrashOnCtrlScroll` to 0 where it is on,
   since Microsoft says a custom combination needs it 0 or absent. The Hyper-V keyboard is left
   alone.

   When the page file can't hold a dump of all of memory, `--fix` sets a dedicated dump file,
   `DedicatedDump.sys` at the root of the dump's drive, as large as memory plus 257 MiB. Windows
   creates it at that size at the next restart and keeps it, so on a machine with 64 GiB of
   memory it takes 64.3 GiB of disk. `--fix` sets it only when the drive has twice that free,
   since Windows needs room to copy the dump out of it into `MEMORY.DMP` after a crash.

3. Restart Windows. Every change takes effect after a restart.

To put back the values `--fix` replaced, run `blackbox doctor --undo` from an elevated prompt,
then restart. `--fix` keeps them in `doctor-undo.txt` in the data directory. Windows doesn't
delete a dedicated dump file `--undo` stops using, so `--undo` names it; delete it after the
restart to free its space.

| Check | `OK` when |
| --- | --- |
| Crash dump type | `CrashDumpEnabled` is automatic (7), kernel (2), complete (1) or active. Small (3) warns: it lacks the kernel memory that shows what the drivers were doing. None (0) fails. |
| Keep MEMORY.DMP when space is low | `AlwaysKeepMemoryDump` is 1, so Windows keeps `MEMORY.DMP` at the next boot even on a full disk. |
| Small dumps kept | `MinidumpsCount` is above Windows' default of 5. |
| Room for the dump | A dedicated dump file, or the boot volume's page file, holds memory plus 257 MiB, the largest dump Windows can write. A kernel or automatic dump holds only the kernel's memory, but no API says how much that will be before a crash, and on a busy machine it reaches most of memory, so less warns, and less than the kernel's pools now fails. A system-managed page file passes for a complete or active dump, since Windows sizes it for one at boot. A dedicated dump file counts at the size of the file on disk, so one set since the last boot warns until a restart creates it. |
| Last crash dump | The newest bug check in `blackbox.db` has no volmgr 161 or 46 event, which Windows logs at the next boot when it couldn't write the dump in full. One that has fails while the room for the dump is short, and warns once it is fixed, since only the next crash shows the fix works. |
| Crash key | A keyboard driver has `CrashOnCtrlScroll` or a `crashdump` combination. It names the combination, decoded from `Dump1Keys` and `Dump2Key` with Microsoft's scan code table. |
| blackbox service | It is installed and running. |
| Recorder | A recorder writes the ring, and its newest sample is at most 5 seconds old. |
| Debugger for dump analysis | The WinDbg app, which provides `cdb.exe`, is installed from the Store or with `winget install Microsoft.WinDbg`. |
| PawnIO CPU sensors | From an elevated prompt, the PawnIO driver is installed and a worker loads its module and lists the CPU channels it reads. Without elevation, the driver being installed is enough, since an elevated recorder, such as the service, can use it. `pawnio = off` in `blackbox.conf` is `OK` too. PawnIO is optional, so a missing driver warns, with the install command; an invalid `blackbox.conf` warns, and so does a processor it has nothing to read on, such as an AMD processor older than Zen; a driver that fails is `FAIL`. See [CPU registers through PawnIO](#cpu-registers-through-pawnio). |
| Free space for MEMORY.DMP | The dump's volume has room for the dump at the next boot: memory plus 257 MiB for a kernel, automatic, complete or active dump. |

`blackbox status` shows the crash key on one line too, worded as the Crash key check words it.

A crash key works from the restart after it was set. A PS/2 keyboard works in more freezes than
a USB one, since its driver runs at a higher interrupt level, and no keyboard works in a freeze
with interrupts masked.

## Find out what went wrong

The recorder reads the event log as it runs and keeps what matters in `blackbox.db`: how each
Windows session ended, and the failures Windows survived. The first time it starts, it reads the
whole log, so the history from before you installed it is there too.

1. List the incidents of the last 60 days:

   ```powershell
   blackbox incidents --since 60
   ```

   Each incident prints its number, local time, class and how many events it counts, then a
   summary and the text to search for:

   ```text
   #50   2026-10-29 21:30:43.773 UTC-07:00  bug check with dump  6 events
         Bug check 0x1A (0x9696, 0xffffa500301857f0, 0x0, 0x0) MEMORY_MANAGEMENT
         Search: BSOD 0x1A MEMORY_MANAGEMENT 0x9696
   #55   2026-12-07 13:07:50.248 UTC-08:00  silent then reset  3 events
         Went silent, then was reset or lost power and was switched back on: silent for 5 min 34 s before Windows started again, with no bug check or button press
         Search: Kernel-Power 41 BugcheckCode 0
   ```

2. Show one in full:

   ```powershell
   blackbox show 55
   ```

   `show` prints why the incident got its class, line by line from the evidence; every related
   event with what it means; the system snapshot of the Windows session it happened in and what
   changed since the incident before; and the key channels for the last 60 seconds before it,
   one row a second, from the 5 minutes of samples copied when it was found. A program's crash
   or hang gets no samples.

   Run `blackbox show 55 --channel board.` to see the motherboard readings saved with
   the incident, even after the ring has overwritten the original samples. Repeat
   `--channel` to match more names, or use `--all` for every archived channel.

   To inspect every saved sample at its original resolution, run
   `blackbox show 55 --samples --channel board.`. Use `blackbox show 55 --samples --all`
   to print the entire timeline.

   An incident from before the recorder ran has no snapshot and no samples; the event log is all
   there is for it.

3. Search for the text after `Search:`, as with `decode`.

`incidents` and `show` need no elevation: users can read `%ProgramData%\blackbox`.

| Class | What it means |
| --- | --- |
| `bug check with dump` | A blue screen, and Windows wrote its crash dump. |
| `bug check without dump` | A blue screen whose dump wasn't written (volmgr 161 or 46), or isn't recorded as written. |
| `manual crash` | Bug check `0xE2`: someone pressed the crash key, usually during a freeze. |
| `power button bug check` | Bug check `0x1C8`: Windows turned a held power button into a bug check. |
| `thermal shutdown` | Windows shut down for a critical thermal event the firmware reported (Kernel-Power 86). |
| `power button hold` | The power button was held until the machine turned off, and Windows saw it. |
| `silent then reset` | The recorder's samples stopped more than 2 minutes, and less than an hour, before the next boot, with no bug check or button press. The machine hung and was reset, or lost power and was switched back on; Windows can't tell these apart. When Kernel-Power 41 says it was going to sleep or waking, the gap includes time asleep. |
| `hard reset or power loss` | Windows stopped with no bug check or button press, within 2 minutes of the next boot, or more than an hour before it. A power cut, a reset button and a power supply or thermal trip look the same to Windows. Without the recorder's samples, only Windows' last-alive stamp says when it stopped, and that stamp can be minutes late, so a longer gap is this class too, with the reasons saying a freeze can't be told from a sudden stop. |
| `recorder stopped` | The recorder stopped without its clean-shutdown marker while Windows kept running: its process was killed or crashed. |
| `hardware error` | A WHEA hardware error, such as a corrected machine check. |
| `kernel live dump` | A kernel component failed and Windows recovered with a live kernel report, such as a GPU engine reset (`0x141`). |
| `display driver error` | Display 4101, or an event from the NVIDIA driver. |
| `storage error` | A disk, storage controller or NTFS error or warning. |
| `app crash`, `app hang` | A program crashed, or hung and was closed. |
| `resource exhaustion` | Windows ran low on virtual memory. |
| `device failure` | A device was removed because it reported it was failing. |

A storm of one failure is one incident: an event of the same class and grouping key less than
30 minutes after the incident's last event counts in it.

## Read the ring after a crash

1. Check how the recorder stopped:

   ```powershell
   blackbox status
   ```

   `stopped without a clean shutdown` means the recorder was killed, Windows crashed or froze,
   or the machine lost power. The newest sample is the last moment it recorded. Once the
   service starts again after a reboot, the previous session keeps the same verdict and time.

2. Print the samples before it:

   ```powershell
   blackbox tail --seconds 30
   ```

   The default columns summarize the machine: CPU package power, frequency and utility, GPU
   temperature, power and clock, the newest `NVMe` temperature and the sampler's interval. A
   `sampler.interval` far above 100 ms means the machine stalled before the end.

3. Look at other channels by part of their name, or at all of them:

   ```powershell
   blackbox tail --seconds 10 --channel gpu0 --channel nvme0
   blackbox tail --seconds 2 --all --ages
   ```

   `--ages` shows, after each value, how long ago it last changed. NVML updates GPU power every
   250 ms and the `NVMe` log is read every 10 seconds, so their ages grow between updates.

Copy `ring.bin` somewhere safe before the service has run for another half hour, since the ring
then starts to overwrite the crash.

## Decode what Windows recorded

`blackbox decode` reads the hardware errors, bug checks and unexpected restarts that Windows
wrote to the System log, decodes each one, and prints a fingerprint you can search the web for.
It needs no elevation and doesn't need the recorder.

1. Decode the last 60 days:

   ```powershell
   blackbox decode --since 60
   ```

   Each event prints its local time, provider and event ID, what it means, and a `Search:` line:

   ```text
   2026-12-07 21:13:35.642 UTC-08:00  Microsoft-Windows-WHEA-Logger 19
     Corrected Machine Check: Internal parity error, bank 0, APIC ID 7, corrected, MCi_STATUS 0x9000004000010005 [VAL EN], corrected count 1, GenuineIntel 906ED
     Search: WHEA-Logger 19 Corrected Machine Check Internal parity error bank 0 MCi_STATUS 0x9000000000010005 GenuineIntel 906ED
   ```

2. Read the summary at the end. It lists each distinct failure once, with how many times it
   happened and when it first and last happened:

   ```text
   24 events, 4 distinct fingerprints:
       2 x  2026-10-29 21:33:26.953 UTC-07:00 to 2026-10-29 21:33:42.311 UTC-07:00  BSOD 0x1A MEMORY_MANAGEMENT 0x9696
      16 x  2026-10-30 23:43:04.265 UTC-07:00 to 2026-12-07 21:13:35.642 UTC-08:00  WHEA-Logger 19 Corrected Machine Check Internal parity error bank 0 MCi_STATUS 0x9000000000010005 GenuineIntel 906ED
   ```

   A bug check appears twice, as `BugCheck` event 1001 and as Kernel-Power event 41, and both
   give the same fingerprint.

3. Search for the text after `Search:`. It holds only values that stay the same each time the
   same failure happens, so other people's reports of it match. Its `MCi_STATUS` leaves out the
   bits that change between reports of one error: `OVER`, Intel's corrected error count and
   threshold status, and on AMD Scalable MCA the core that reported it. So it can differ from
   the value in the summary line above it, which shows the register as Event Viewer does.

4. To keep the evidence or read it with another tool, print JSON:

   ```powershell
   blackbox decode --since 60 --json > decoded.json
   ```

   The file is an array with one object per event, oldest first. Each object holds the summary,
   the search string and grouping key, the event's provider, ID and UTC time, and what it says:
   for a WHEA event, the error source, the machine check (bank, `MCi_STATUS` with its severity,
   flags and error code, APIC ID, and AMD's `IPID` and `SYND`), the CPU signature, the record's
   severity and section type names; for a bug check, the code, name, parameters and NTSTATUS
   texts; for an unexpected restart, its bug check and the power button and sleep fields. It leaves
   out the record's raw bytes, which hold values that can identify the machine, such as its
   platform ID and a PCI Express device's serial number.

blackbox doesn't say what caused a failure. It names each code as the specification or Windows
itself names it, and leaves the research to you.

| Event | What `decode` reads from it |
| --- | --- |
| WHEA-Logger, any ID | The `RawData` record: its sections, the machine check bank, `MCi_STATUS` and its error code, AMD's `IPID` and `SYND`, the CPU signature, memory and PCI Express details |
| `BugCheck` 1001 | The bug check code and its four parameters, named from Windows' own message table |
| Kernel-Power 41 | The bug check before the restart, if any, and whether the power button was pressed or held |

## Keep and analyze the dumps

Windows overwrites `MEMORY.DMP` at the next crash, deletes small dumps past `MinidumpsCount`,
and keeps one full live kernel dump per 5 days. So the service copies new crash evidence into
its own archive, `%ProgramData%\blackbox\archive`, when it starts and whenever an event about a
dump or a kernel report arrives:

- the small dumps in `MinidumpDir`;
- the `.dmp` files in `LiveKernelReports` and its folders;
- the files of Windows Error Reporting's kernel report folders, `Kernel_*`, `LiveKernelEvent*`
  and `BlueScreen*`, queued or archived, under `%ProgramData%\Microsoft\Windows\WER`.

Each copy goes in a folder named for its report or the folder Windows keeps it in, such as
`archive\Minidump`, and the incident links to it. A file whose contents the archive already
holds isn't copied again. `MEMORY.DMP`, and any file larger than 512 MiB, isn't copied: the incident records
its path, size, time and the SHA-256 of its first 64 MiB. The copies take at most 2 GiB; past
that, the oldest copies are deleted, and their records stay. Windows' own files are only read,
never changed or deleted. Only SYSTEM and Administrators can read the archive, since dumps hold
kernel memory.

When WinDbg is installed, the service then runs the debugger's `!analyze -v` on each copied
dump, one at a time, in the background, at below-normal priority, with a 5-minute limit. `show`
prints each archived file with the bug check, failure bucket, faulting module, image and version,
process and the top of the stack, and the incident's `Search:` line gains the failure bucket and
the module and version. A run that can't load the right symbols, such as before the network is
up, or that runs out of time is tried again at the next pass.

Reading Windows' dump and report folders needs administrator rights. `blackbox run` from a prompt
that isn't elevated logs a warning that names what it couldn't read, and goes on recording.

To analyze any dump yourself, such as one you copied from another machine:

```powershell
blackbox analyze C:\dumps\102926-16812-01.dmp
```

It prints the same fields, and the words it would add to a search. The first run downloads the
symbols it needs from Microsoft's symbol server, which can take minutes; later runs read them
from the cache. From a prompt that isn't elevated, the cache is `%LOCALAPPDATA%\blackbox\symbols`.
Analyzing a dump in `C:\Windows\Minidump` needs an elevated prompt, since only administrators can
read it.

## Commands

| Command | Does |
| --- | --- |
| `blackbox` or `blackbox tui [--tab NAME]` | Opens the [dashboard](#use-the-dashboard) with interactive input and output. |
| `blackbox sensors [--channel TEXT]` | Shows the latest, minimum, and maximum readings over the last 30 seconds. The filter ignores case. |
| `blackbox tray [start]` or `blackbox tray stop` | Shows or hides the icon for this session. |
| `blackbox tray enable` or `blackbox tray disable` | Shows or hides the icon now and sets whether it starts at sign-in. |
| `blackbox tray status` | Reports whether the tray is running and whether it starts at sign-in. |
| `blackbox update [check]` | Checks GitHub for a newer stable release. |
| `blackbox update install` | Verifies a newer installer and starts setup. See [Update](install.md#update). |
| `blackbox update policy [MODE]` | Shows the current policy or sets it to `off`, `notify`, or `auto` for this user. |
| `blackbox run [--duration SECONDS]` | Records in the foreground until Ctrl+C or the duration ends. |
| `blackbox status [--all]` | Shows recorder health, sample age, the crash key and recent readings. Add `--all` for every source and channel. |
| `blackbox tail [--seconds N] [--channel TEXT]... [--all] [--ages]` | Prints the samples of the last `N` seconds before the newest, 5 by default, one row each. |
| `blackbox decode [--since DAYS] [--json]` | Decodes the WHEA errors, bug checks and unexpected restarts in the System log, oldest first, each with a search fingerprint. Without `--since` it reads the whole log. |
| `blackbox incidents [--since DAYS] [--filter TEXT]` | Lists incidents oldest first. The optional filter matches part of the number, class, summary or search fingerprint, ignoring case. |
| `blackbox show ID [--samples] [--channel TEXT]... [--all]` | Prints the incident, evidence, system changes and samples for the last minute. Use `--samples` for just the complete saved timeline. Choose channels as in `tail`. |
| `blackbox doctor [--all]` | Checks whether a crash or freeze will leave evidence. Add `--all` for explanations and manual fixes. |
| `blackbox doctor --probe` | Reads live motherboard sensors once without starting a recording or changing settings. |
| `blackbox doctor --fix [--crash-key [COMBO]] [--yes]` or `blackbox doctor --undo` | Applies the recommended dump settings, and with `--crash-key` the default crash key or the combination `COMBO` names, such as `right-ctrl+backspace`, or restores the previous values. Both need an elevated prompt. |
| `blackbox analyze DUMP` | Runs the debugger's `!analyze -v` on a dump and prints the bug check, failure bucket, faulting module and version, process and stack. Needs WinDbg. |
| `blackbox install` | Copies the program to `%ProgramFiles%\blackbox`, registers that copy as the service and starts it. Needs an elevated prompt. |
| `blackbox uninstall` | Stops and removes the service and the copy, keeping the ring and log. Needs an elevated prompt. |
| `blackbox service` | The service's entry point. The service control manager runs it; from a prompt it fails. |

Use `--data-dir PATH` or `BLACKBOX_DATA_DIR` to select a recording directory. Tray and update
settings belong to your Windows account. Commands exit 0 on success, 1 on an error, and 2 on
a usage mistake. For scripts, use an explicit command such as `blackbox status`. With redirected
output and no arguments, `blackbox` prints usage and exits 2.

## Files

| File | Holds |
| --- | --- |
| `%LOCALAPPDATA%\blackbox\updates` | Your update policy, cached release version, and temporary update files. |
| `%ProgramData%\blackbox\ring.bin` | The ring: the newest 34 minutes or so of samples, in 32 MiB. |
| `%ProgramData%\blackbox\blackbox.log` | The service's log, moved to `blackbox.log.old` once it passes 10 MiB. |
| `%ProgramData%\blackbox\blackbox.db` | The incident database: the captured events, the incidents, a system snapshot per recorder session, 5 minutes of samples before each incident, the archived files and their analyses. |
| `%ProgramData%\blackbox\archive` | Copies of dumps and kernel error reports, at most 2 GiB. Only SYSTEM and Administrators can read it. |
| `%ProgramData%\blackbox\symbols` | The debugger's symbol cache. |
| `%ProgramData%\blackbox\doctor-undo.txt` | The values `doctor --fix` replaced, which `doctor --undo` puts back. |
| `%ProgramData%\blackbox\blackbox.conf` | Optional settings, which you write: `pawnio = off` turns the PawnIO readings off. See [CPU registers through PawnIO](#cpu-registers-through-pawnio). |

`blackbox run` logs to the console instead. With `--data-dir`, the ring and the database are in
that directory.

The database keeps an incident, its events and its copied samples for a year after its last
event, and the events no incident uses for a year. An incident with samples takes about 2.5 MiB,
and one without a few kilobytes. The first start reads the whole event log, which on a
machine whose logs are full takes a few seconds and a few megabytes.

## Sources

| Source | Reads | Every |
| --- | --- | --- |
| `pdh` | CPU power (RAPL), frequency, utility and limit flags, disk latency and queue, memory commit and available memory | 100 ms |
| `nvml` | NVIDIA GPU temperature, power, clocks, utilization and clock-event reasons | 100 ms |
| `nvml-slow` | NVIDIA GPU fan speed and PCIe link | 1 s |
| `adl` | AMD GPU temperatures (edge, hotspot, memory), power, clocks, utilization, fan and video memory in use | 100 ms, or 1 s if a read costs over 1 ms |
| `igcl` | Intel GPU temperatures, power, clocks, utilization, fan and, on Arc cards, video memory in use | 100 ms, or 1 s if a read costs over 1 ms |
| `d3dkmt` | Every GPU's temperature, power share, fan speed and memory clock | 100 ms |
| `nvme` | NVMe temperatures, wear, spare, unsafe shutdowns and media errors | 10 s |
| `pawnio` | With the PawnIO driver: Intel package temperature and limit reasons, or AMD Tctl and CCD temperatures | 100 ms, or 1 s if a read costs over 1 ms |
| `pawnio-cores` | With the PawnIO driver, on Intel: each core's temperature and requested voltage (VID) | 1 s |
| `board` | Voltages, temperatures and fan speeds on supported ITE and Nuvoton hardware monitors | 500 ms |
| `hwinfo` | Board and cooling readings from an existing HWiNFO shared memory session | 1 s, subject to the publisher's polling rate |

None of the sources above `pawnio` needs a driver beyond the graphics driver you already have,
or elevation. The PawnIO sources need the PawnIO driver, which you install yourself, and an
elevated recorder, such as the service. A source that
has nothing to read here, such as NVML without an NVIDIA GPU, shows as `absent` in
`blackbox status`. A source that fails while recording is
retried with a growing delay, up to once a minute, and the log says when it fails and recovers.
A source whose read stops returning, such as a GPU driver during a reset, keeps its last values
with a growing age, shown by `--ages`, while every other source keeps updating; the log names it
after 5 seconds.

### GPU channels

Each vendor's GPUs have channels of their own, so a machine with an Intel integrated GPU and an
NVIDIA card records both without a clash:

| GPUs | Channels start with | Numbered by |
| --- | --- | --- |
| NVIDIA, through `nvml` | `gpu0.`, `gpu1.` | NVML's order |
| AMD, through `adl` | `amdgpu0.`, `amdgpu1.` | Place on the PCI bus |
| Intel, through `igcl` | `intelgpu0.`, `intelgpu1.` | Place on the PCI bus |
| Any, through `d3dkmt` | `adapter0.`, `adapter1.` | Windows' adapter order |

Names that mean the same thing match across vendors: `temperature`, `power`, `clock.graphics`,
`clock.memory`, `utilization`, `memory_utilization` and `fan` (percent). AMD and Intel GPUs can
also have `temperature.hotspot`, `temperature.memory`, `fan.rpm` and `memory.used` (GiB). A GPU
records only the channels its driver answers; Intel integrated GPUs, for example, often report no
temperature. `blackbox status --all` shows each source's GPUs with their PCI place, and for `adl` and
`igcl` what one read cost when the source opened.

`--channel gpu` picks every vendor's GPUs, since it matches part of a name.

The `adl` and `igcl` readings haven't been checked on real AMD or Intel GPUs yet: they follow
AMD's and Intel's published headers and samples, and on a machine without those GPUs both
sources show as `absent`. Compare their values with the vendor's own tool, such as AMD Software
or Intel Graphics Software, before you rely on them.

### Motherboard sensors

1. Run `blackbox doctor --probe` in an administrator terminal to see live sensors. Direct
   readings require [PawnIO](#cpu-registers-through-pawnio). You can probe without installing the
   blackbox service.
2. Start or restart the recorder after changing providers. The recorder discovers the available
   channels when it opens a session.
3. Run `blackbox status --all` to see the channel names and the reason a source is absent.
4. Run `blackbox tail --channel board. --seconds 5` for the last five seconds of board data.
   Narrow the filter to `vrm`, `fan`, or a full channel name.

Direct channels start with `board.0.` or `board.1.` for the two possible controller slots.
On boards with known wiring, look for names such as `board.0.vcore`, `board.0.rail.12v`,
`board.0.vrm.temperature` and `board.0.fan.cpu`. Vcore is a board measurement. A core's
`vid` is the voltage it requests. They can differ.

On other boards with a supported chip, blackbox shows numbered inputs. A numbered voltage
such as `board.0.voltage.2` measures the voltage at the chip pin. The board's voltage divider
can make it much lower than the supply voltage. Only use a named rail to judge that rail.
An unnamed temperature has no confirmed location. Zero RPM means no pulses on a known
header or one that previously spun. An unconnected header can also produce no pulses.
A missing value means blackbox has no reading.

For additional boards, enable **Shared Memory Support** in HWiNFO's sensor settings and
start HWiNFO before blackbox. To refresh service discovery after sign-in, run
`Restart-Service blackbox` as administrator. The `board.hwinfo.` channels include the
original sensor group and reading name. Blackbox never starts HWiNFO. Its free edition
[limits shared memory to 12 hours](https://www.hwinfo.com/licenses/). A stopped or stale
publisher leaves gaps. Some firmware exposes no usable VRM, fan or voltage readings.

Choose the providers in `blackbox.conf` in the recording directory. Restart the recorder
after editing the file.

| Setting | Motherboard sources |
| --- | --- |
| `board = auto` (default) | Both available sources, identified separately |
| `board = pawnio` | Direct hardware monitor only |
| `board = hwinfo` | Shared readings only, useful when another tool already polls the board |
| `board = off` | Neither source. CPU monitoring is independent. |

`pawnio = off` always disables direct driver access, including motherboard access.
Blackbox never sets fan speeds, voltage levels or sensor enable bits.

### CPU registers through PawnIO

Windows gives programs no CPU temperatures and no reason when the processor slows down. Both sit
in processor registers that only a kernel driver can read. blackbox reads them through
[PawnIO](https://pawnio.eu), a signed driver that LibreHardwareMonitor also uses.
blackbox never installs a driver itself: installing PawnIO is how you choose to have these
readings.

What it adds:

| Processor | Channels | Every |
| --- | --- | --- |
| Intel | `cpu.package.temperature` | 100 ms |
| Intel, family 6 | `cpu.limit_reasons.<reason>` and `cpu.ring.limit_reasons.<reason>`: 1 while that limit holds the cores, or the ring, below the frequency Windows asked for, else 0 | 100 ms |
| Intel | `cpu.N.temperature` for each core, and on family 6 `cpu.N.vid`, the voltage the core asks for, in volts | 1 s |
| AMD Zen (Ryzen, Threadripper and EPYC from 2017 on) | `cpu.tctl`, the temperature AMD's fan control reads; `cpu.tdie` too on the Ryzen 1600X, 1700X, 1800X and 2700X and Threadripper 1000 and 2000, whose Tctl reads 10 to 27 C above the die; `cpu.ccdN.temperature` for each chiplet | 100 ms |

`N` is the number of the core's first logical processor, as in `cpu.N.frequency`, so on a
processor with two threads per core the cores are `cpu.0`, `cpu.2`, `cpu.4` and so on. The
reasons of `cpu.limit_reasons` are the status bits that the Intel SDM names for register 0x64F:
`prochot`, `thermal`, `residency_state_regulation`, `running_average_thermal_limit`,
`vr_thermal_alert`, `vr_thermal_design_current`, `other`, `pl1`, `pl2`, `max_turbo_limit` and
`turbo_transition_attenuation`. Those of `cpu.ring.limit_reasons` are `prochot`, `thermal`,
`vr_thermal_alert`, `amps`, `pl1` and `pl2`. `blackbox tail --channel limit_reasons` shows them.

The per-core channels are read once a second, because reading a core's register wakes that core
when it sleeps, which would change the power and frequency the recorder is there to watch.
Package-wide registers are read every 100 ms on whatever core blackbox already runs on.

To add them:

1. Install PawnIO from an elevated prompt:

   ```powershell
   winget install namazso.PawnIO
   ```

2. Restart the recorder: `Restart-Service blackbox` from the elevated prompt for the service, or
   start `blackbox run` again from an elevated prompt.
3. Check `blackbox status --all`. `pawnio` lists its channels, the driver's version and what a read
   costs. Without the driver it says `absent` and how to install it. `blackbox doctor` from an
   elevated prompt starts a worker and says how many channels it reads.

The CPU worker calls only the read functions of `IntelMSR` and `AMDFamily17`. A separate
worker uses `LpcIO` to select and read the motherboard monitor's registers. If a
read hangs, the recorder stops that process and starts another after a delay, and the other
sources go on recording meanwhile. The AMD temperature reads take the `Global\Access_PCI` mutex
that LibreHardwareMonitor uses, so the two programs don't collide.

To turn off PawnIO without uninstalling the driver, set `pawnio = off` in
`%ProgramData%\blackbox\blackbox.conf` as administrator, then restart the recorder.
With `--data-dir`, put the file there instead. The default is `pawnio = on`. Put one
setting per line. Duplicate or unknown settings disable the optional CPU and board sources.
`blackbox status --all` shows the error. Other sources keep recording.

Some games' anti-cheat software objects to kernel drivers. FACEIT blocked PawnIO until PawnIO
2.1.0 because its signing certificate had been shared with cheat software. Whether Riot Vanguard,
Easy Anti-Cheat or BattlEye object to PawnIO is unknown. Some anti-cheats object to a driver being
installed at all, so `pawnio = off` may not be enough; if a game refuses to start, uninstall
PawnIO from Windows Settings, under Apps.

The Intel CPU readings were checked on a Core i9-9900K. The AMD readings follow Linux's
`k10temp` driver and still need a hardware check. Compare them with your vendor's tool.
