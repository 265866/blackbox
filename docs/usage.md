# Use blackbox

This page is for someone who has blackbox installed and wants to record, check the recorder,
and read what the hardware did before a crash. It covers every command and where the files
live. [Install](install.md) covers getting the program.

The commands are for PowerShell or Command Prompt.

## Record in the background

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

   `Recorder:` says `recording`, and `Newest sample:` is less than a second old.

To stop and remove the service, run `blackbox uninstall` from an elevated prompt. It also
removes the copy in `%ProgramFiles%\blackbox` and the event log source. The ring and log stay in
`%ProgramData%\blackbox` until you delete the directory.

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

## Read the ring after a crash

1. Check how the recorder stopped:

   ```powershell
   blackbox status
   ```

   `stopped without a clean shutdown` means the recorder was killed, Windows crashed or froze,
   or the machine lost power. The newest sample is the last moment it recorded. Once the
   service starts again after a reboot, the line `Before that:` keeps the same verdict and time
   for the session that ended.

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

## Commands

| Command | Does |
| --- | --- |
| `blackbox run [--duration SECONDS]` | Records in the foreground until Ctrl+C or the duration ends. |
| `blackbox status` | Shows the ring, whether a recorder writes it, the newest sample, how the last session ended, and every source and channel. |
| `blackbox tail [--seconds N] [--channel TEXT]... [--all] [--ages]` | Prints the samples of the last `N` seconds before the newest, 5 by default, one row each. |
| `blackbox install` | Copies the program to `%ProgramFiles%\blackbox`, registers that copy as the service and starts it. Needs an elevated prompt. |
| `blackbox uninstall` | Stops and removes the service and the copy, keeping the ring and log. Needs an elevated prompt. |
| `blackbox service` | The service's entry point. The service control manager runs it; from a prompt it fails. |

Every command takes `--data-dir PATH`, or reads `BLACKBOX_DATA_DIR`. Each exits 0 on success, 1
on an error, which it prints after `error:`, and 2 on a usage mistake.

## Files

| File | Holds |
| --- | --- |
| `%ProgramData%\blackbox\ring.bin` | The ring: the newest 34 minutes or so of samples, in 32 MiB. |
| `%ProgramData%\blackbox\blackbox.log` | The service's log, moved to `blackbox.log.old` once it passes 10 MiB. |

`blackbox run` logs to the console instead. With `--data-dir`, the ring is `ring.bin` in that
directory.

## Sources

| Source | Reads | Every |
| --- | --- | --- |
| `pdh` | CPU power (RAPL), frequency, utility and limit flags, disk latency and queue, memory commit and available memory | 100 ms |
| `nvml` | NVIDIA GPU temperature, power, clocks, utilization and clock-event reasons | 100 ms |
| `nvml-slow` | NVIDIA GPU fan speed and PCIe link | 1 s |
| `d3dkmt` | Every GPU's temperature, power share, fan speed and memory clock | 100 ms |
| `nvme` | NVMe temperatures, wear, spare, unsafe shutdowns and media errors | 10 s |

None needs a driver or elevation. A source that has nothing to read here, such as NVML without
an NVIDIA GPU, shows as `absent` in `blackbox status`. A source that fails while recording is
retried with a growing delay, up to once a minute, and the log says when it fails and recovers.
A source whose read stops returning, such as a GPU driver during a reset, keeps its last values
with a growing age, shown by `--ages`, while every other source keeps updating; the log names it
after 5 seconds.
