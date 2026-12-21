# Design

How blackbox works and why. Update this page in the same change as the code it
describes.

## Goals

blackbox is for the owner of a Windows desktop that crashes, freezes, reboots or loses power
without a clear cause. After the next boot they need to see what the hardware was doing in the
seconds before: power, clocks, temperatures, load and disk health.

Requirements:

- Record every 100 ms, always, at a cost well under 1% of one CPU core.
- Keep the newest samples through a process kill, a bug check, a hard freeze and a sudden power
  loss, losing at most the last 250 ms that a power loss interrupts.
- Never make the machine less stable. The recorder reads driverless sources, plus CPU registers
  through the PawnIO driver only when the user has installed it, from a process of its own. A
  source that fails is retried, never fatal.
- Run as a Windows service that starts with Windows, and in the foreground for testing.

This version records driverless sources into a disk ring, captures the event log into an
incident database as it runs, classifies how each Windows session ended, groups the failures
Windows survived, and keeps a system snapshot per recorder session and the samples before each
incident. It checks whether a crash will leave a dump (`doctor`), copies the dumps and kernel error
reports Windows keeps into an archive of its own, and runs the debugger's analysis on each dump.
With PawnIO installed it also records CPU temperatures, Intel limit reasons, core voltages
and supported motherboard sensors. It can also read board data shared by HWiNFO.
The ETW buffer that lands in crash dumps is still planned.

## Architecture

Three crates, each with one job:

| Crate | Owns |
| --- | --- |
| `blackbox_core` | The data shapes, the sampling schedule, the recorder's threads, the ring format, its writer and its recovery reader, the `status` and `tail` reports, the settings file, the CPU register decoders and the PawnIO worker's read plan and line protocol, the crash evidence decoders and fingerprints, and the incidents: the event kinds, the boot classifier, the grouping, the system snapshot and its comparison, the SMBIOS memory parser and the incident database; `doctor`'s checks and the registry changes it plans; the crash archive's scan, copies, deduplication and budget; and the reading of the debugger's `!analyze -v`. It makes no Windows calls, so every part runs in tests against stand-ins, a temporary database or temporary folders. |
| `blackbox_win` | Every Win32 and FFI call, and the only crate allowed unsafe code: the sensor sources, the PawnIO client and its worker process, the ring file, the timers, Ctrl+C, elevation, the data directory's access rights, the service, the event log reader and subscriptions, Windows' message tables, and the registry, firmware table and drive queries the system snapshot reads, the dump and crash key settings `doctor` reads and writes, the service's state, finding and running the debugger, and the archive folder's access list and the owner checks of what it copies. It implements the traits `blackbox_core` defines. |
| `blackbox` | The command line, terminal dashboard, tray actions, and update policy and verification. It wires the two crates together and runs the capture and archive threads. |

### Terminal dashboard and tray

With no arguments, blackbox opens the dashboard when both input and output are
terminals. Explicit report commands keep their output suitable for scripts. The dashboard
and `sensors` read the same 30-second window. After the first scan, a worker checks the ring
once a second for new blocks. A change of session or a gap in the sequence forces a fresh
scan. Pausing holds the displayed samples in memory, so the recorder can keep writing.
Incident timelines read the samples in the database even after the ring wraps.

The Windows service runs as SYSTEM. The optional tray runs in the signed-in user's session
so it can open the dashboard in that user's terminal. `blackbox_win` owns the notification
icon, the per-user startup entry, and the Windows calls that launch setup.

### Update verification

The dashboard and tray check for releases according to the user's [update policy](install.md#choose-when-to-check).
Only notifications can use a cached version. Before installing, blackbox asks GitHub for
the latest stable release and builds the download URLs from its version. It opens the
installer and its parent directories without write or delete sharing, rejects links, and
verifies the installer's Sigstore attestation.
The signed statement must name the expected setup file and its SHA-256 digest. The verifier
checks the transparency log, the repository identity, and the release workflow on `main`
running on a GitHub-hosted runner.

Setup needs to replace the installed executable. The updater signals the user's other
installed dashboards and tray to close before requesting elevation. It holds the signal
until the installer creates its mutex. New sessions check both before opening. The updater
declines to replace a manually registered recorder. Removing the service clears the
installer's ownership record.

### Data shapes

- A **channel** is one value a source measures, such as `cpu.package.power` in watts. Its id is
  the FNV-1a hash of its key, so the same sensor has the same id in every session.
- A **sample** holds every channel's value at one 100 ms tick, stamped with the session's
  monotonic time and the wall-clock time. Each value carries its **age**: the milliseconds since
  it last changed. NVML updates GPU power every 250 ms and the NVMe log changes slowly, so a
  repeated value shows its age rather than looking fresh.
- A **source** reads a group of channels. It reports what it found when it opens: available
  with a channel count, absent (such as NVML without an NVIDIA driver), or failed with a reason.

### Threads

```text
worker per source (its own timer) ── reads its source ─┐
                                                       ├─> board of latest values and ages
worker per source (its own timer) ── reads its source ─┘                │
                                                                        v
sampler (100 ms timer) ── copies the board into a sample ─> queue ─> writer (250 ms timer)
                                                                     commits to the ring,
                                                                     write-through
```

A capture thread beside them reads the event log into the incident database, as
[Capturing events](#capturing-events) says. It shares nothing with the threads above but the stop
event. An archive thread beside it copies dumps and kernel error reports and analyzes the
dumps, as [The crash archive](#the-crash-archive) says, and shares nothing with them either.

Every source runs on a worker thread of its own: the fast ones every 100 ms, NVML's slow
channels every second and the NVMe health log every 10 seconds. A worker puts each value on the
board with the time it last changed. The sampler never reads a source and the writer never
waits on one, so a read that never returns, such as a driver call during a GPU reset or a
storage query during a disk stall, stalls only its own worker. Its channels keep their last
value with a growing age, which `tail --ages` shows, and the log names the source once its read
has run for 5 seconds. A stalled write blocks only the writer while samples queue for up to a
minute.

Every thread waits on a high-resolution periodic waitable timer and a shared stop event.
Ctrl+C, the service's stop and preshutdown requests, and `run --duration` all signal that event.
The writer then commits what is queued and writes the clean-shutdown marker, and the stop waits
up to 2 seconds for the workers. A worker still stuck in a read is left behind and ends with
the process. The service reports the stop as pending with a 5-second wait hint meanwhile.
`sampler.busy` is the time the fast sources spent reading since the sample before.

### Sources

| Source | Every | Channels | Notes |
| --- | --- | --- | --- |
| `pdh` | 100 ms | CPU package, core, graphics and DRAM power from the Energy Meter (RAPL); CPU frequency, utility, limit flags, DPC and interrupt time; per-processor frequency; disk latency and queue; memory commit, commit limit and available memory | English counter names, so any display language works: each wildcard counter is added in English, and its localized path expanded once when the source opens. Collecting these is most of the recorder's CPU time. |
| `nvml` | 100 ms | Per NVIDIA GPU: temperature, power, graphics, SM and memory clocks, utilization, performance state, clock-event reasons | `nvml.dll` loaded from System32 only |
| `nvml-slow` | 1 s | Fan speed, PCIe link generation and width | These calls cost about 0.5 ms each |
| `adl` | 100 ms or 1 s | Per AMD GPU: edge, hotspot and memory temperatures, power, graphics and memory clocks, graphics and memory activity, fan duty and speed, video memory in use | `atiadlxx.dll` loaded from System32 only; `ADL2_New_QueryPMLogData_Get` and `ADL2_Adapter_DedicatedVRAMUsage_Get`. Unverified on AMD hardware |
| `igcl` | 100 ms or 1 s | Per Intel GPU: GPU and memory temperatures, power, graphics and memory clocks, utilization, fan, and on a discrete card video memory in use | `ControlLib.dll` loaded from System32 only; `ctlPowerTelemetryGet` and `ctlMemoryGetState`. Unverified on Intel hardware |
| `d3dkmt` | 100 ms | Per adapter: temperature, power as a share of its limit, fan speed, memory clock | Vendor-neutral; the summary GPU temperature when NVML is absent |
| `nvme` | 10 s | Per NVMe drive: composite and sensor temperatures, spare, wear, unsafe shutdowns, media errors | Health log page 02h through `IOCTL_STORAGE_QUERY_PROPERTY`, with no access rights |
| `pawnio` | 100 ms or 1 s | Intel: package temperature, the status bits of `MSR_PERF_LIMIT_REASONS` and `MSR_RING_PERF_LIMIT_REASONS`. AMD Zen: Tctl, Tdie where it differs, each CCD's temperature | Through the PawnIO driver, in the worker process [CPU registers through PawnIO](#cpu-registers-through-pawnio) describes. Unverified on real hardware |
| `pawnio-cores` | 1 s | Intel: each core's temperature and requested voltage | As `pawnio`, each read on its own core |

#### AMD and Intel GPUs

`adl` and `igcl` follow `nvml`: each loads its vendor's library from System32 at run time, never
from the search path and never bundled, since the libraries come with the graphics driver and
aren't ours to ship. No library means no driver, and a library that starts but finds no GPU
means the driver was left behind; either way the source is absent, not failed. Each GPU
gets a key of its vendor and its place in PCI bus order, `amdgpu0` or `intelgpu0`, so it keeps
its channels across boots and never shares a key with an NVIDIA `gpu0`. ADL lists a logical
adapter per display output, so its entries are merged by PCI location first. Channels that mean
the same as NVML's carry NVML's names and units.

Neither vendor documents what a read costs, and no AMD or Intel GPU was at hand to measure, so
each source times five reads when it opens (IGCL's spaced 60 ms apart, past the 50 ms for which
it repeats a reading). It is read every 100 ms if the median read takes
1 ms or less, and every second otherwise, which keeps one slow driver inside the fast sources'
budget; `blackbox status` shows the cost it measured.

Each value is checked before it is used. ADL marks every sensor as supported or not, and a
sensor that isn't is no value, not zero. Where a GPU reports two sensors for one metric, the edge
temperature wins over the graphics block's and the board's power over the chip's. IGCL tags each
item with its unit and data type; an item in another unit than the channel's, or of a type the
code doesn't know, is no value. IGCL gives energy and busy time as counters, so power and
utilization are the change between two reads divided by the change in IGCL's own timestamp. The
driver refreshes its telemetry at most every 50 ms and returns the same read in between, which
leaves the previous read in place rather than giving a zero; a counter that goes backwards starts
over. Each C structure has its size and the offsets of the members read checked at compile time
against the published header.

The readings are unverified on real hardware: the machine this was built on has only an NVIDIA
GPU, and Windows lists no Intel display device there, so the processor's integrated GPU is
off. What is verified there is that both sources report absent with the reason and change
nothing else.

### Motherboard sensors

The motherboard reader uses the same worker protocol and deadlines as the CPU reader.
It has a separate worker process and a 500 ms sampling period. The supervisor accepts a
replacement worker only if the channel list still matches. A busy bus or a failed read
leaves a gap in the recording.

The worker loads the signed [LpcIO module](https://github.com/namazso/PawnIO.Modules/blob/40a95f0c812b09f78e05b2d5aa4614cbcef67b0a/LpcIO.p)
for each configuration port. It holds `Global\Access_ISABUS.HTP.Method` during discovery
and each batch of reads. The module can write ports. Blackbox restricts those calls to
configuration entry and exit, selecting a logical device, and addressing registers and
banks. The recorder sends no addresses or hardware values to the worker. It never
enables a disabled device or clears a firmware I/O lock.

The chip ID, a stable aligned monitor address and a vendor signature must agree.
Chip layouts determine the register encoding. A separate wiring table uses both the chip
and the firmware's baseboard strings to name measured rails, thermistors and fan headers.
An unknown board keeps numbered readings. The mapping sources and calibration limits are
recorded in [the wiring table](../crates/blackbox_core/src/superio/wiring.rs) and
[chip decoder](../crates/blackbox_core/src/superio/chip.rs).

The optional HWiNFO source opens the existing read-only shared memory view under the
publisher's mutex. It checks section bounds, copies at most 4 MiB and releases the handles
on each sample. The parser checks the polling time and identifies each reading by its
sensor ID, instance and reading ID. A reordered table keeps the same channels. Missing
or renamed readings leave gaps until they return or the recorder starts a new session.
The interface has no motherboard category, so the reader filters by type, unit and
original English names. A value from this source always has a `board.hwinfo.` prefix.

### CPU registers through PawnIO

Per-core temperatures, Intel's limit reasons and AMD's die temperatures are processor registers
that only kernel code can read. [PawnIO](https://pawnio.eu) is a signed driver that runs small
signed modules. The user installs the driver to opt in. Blackbox never installs a driver.

**The worker process.** The recorder only opens the PawnIO device to see that it is there. When it
opens, it starts `blackbox pawnio-worker`, its own executable, with pipes on its standard input and
output, in a job object that Windows ends with the recorder however the recorder ends. The worker
loads a module, probes which registers answer, and lists its channels; the recorder builds the
`pawnio` and `pawnio-cores` sources from that list before the ring opens, so the catalog holds them.
Each read of a source is a line on the worker's input, `read fast` or `read slow`, and a line back
with a value per channel, in plain text:

```text
blackbox-pawnio 1
channel fast celsius summary cpu.package.temperature
channel slow volts detail cpu.0.vid
ready PawnIO 2.2.0, IntelMSR from PawnIO.Modules 0.2.12, ...
values fast 43
values slow 1.199951171875
```

A worker that hasn't answered after 2 seconds is killed; until then its channels keep their last
values and age, as any stuck source's do. The source then fails, and the recorder's backoff
decides when the next read starts a new worker, which must list the same channels. A driver call
that never returns can keep a killed process from ending, so while one is still there no new
worker starts, rather than piling up a stuck process per retry. A worker that doesn't answer its
handshake within 10 seconds is killed the same way.

**Modules.** blackbox carries `IntelMSR.bin`, `AMDFamily17.bin` and `LpcIO.bin` from PawnIO.Modules 0.2.12, the
signed release files unmodified, inside the executable with `include_bytes!`. The service runs a
copy in `%ProgramFiles%\blackbox` that only administrators can change, so the module it loads
changes only with the program; module files beside the executable would need the same protection
and their own checks, and the driver checks each module's signature anyway. 0.2.12 is the first
release whose `IntelMSR` allows reading 0x64F and 0x6B1. The modules are under the LGPL 2.1 or
later; their exact source is in `crates/blackbox_win/pawnio/source`, and the release's
`THIRD-PARTY-LICENSES.html` holds the license and where the source is. The
driver is under the GPL with an exception for programs that use it only through its device I/O
controls, as blackbox does: `IOCTL_PIO_LOAD_BINARY`, `IOCTL_PIO_EXECUTE_FN` and
`IOCTL_PIO_VERSION`, from the driver's `pawnio_um.h`, with the call layout of its `PawnIOLib`.

**CPU reads.** The CPU worker calls `ioctl_read_msr` and `ioctl_read_smn`. Both CPU
modules also have `ioctl_write_msr`, which no code path calls. Neither read takes a processor, so
a per-core read moves the worker's thread onto that core with `SetThreadGroupAffinity` and back,
as LibreHardwareMonitor does. An SMN read writes the address to the root complex's index register
before it reads the data register, so a read is made while holding `Global\Access_PCI`, the mutex
LibreHardwareMonitor takes for the same registers, waiting at most 10 ms; when another program
holds it longer, the read is skipped and the last values repeat and age.

**What is read.**

| Processor | Registers | Decoded by |
| --- | --- | --- |
| Intel | `MSR_TEMPERATURE_TARGET` (0x1A2) once per core at the probe, for TjMax in bits 23:16; `IA32_THERM_STATUS` (0x19C) per core and `IA32_PACKAGE_THERM_STATUS` (0x1B1), whose bits 22:16 count degrees below TjMax when bit 31 says the reading is valid | Intel SDM Vol. 3B; Linux `coretemp`; LibreHardwareMonitor's `IntelCpu.cs` |
| Intel, family 6 | `IA32_PERF_STATUS` (0x198) per core: bits 47:32 in 1/8192 V, defined from Sandy Bridge on; a core whose field reads 0 gets no channel | Intel SDM Vol. 4; LibreHardwareMonitor |
| Intel, family 6 | `MSR_PERF_LIMIT_REASONS` (0x64F) and `MSR_RING_PERF_LIMIT_REASONS` (0x6B1): the status bits only, each its own channel of 0 or 1. The log bits stay sticky until software clears them, which is a write | The SDM's table for 6th generation Core processors and later; Linux turbostat for the ring |
| AMD family 17h, 19h, 1Ah | SMN 0x59800: Tctl in eighths of a degree in bits 31:21, less 49 when bit 19 is set or bits 17:16 are 3; Tdie is Tctl less 10 to 27 on the six processor names k10temp lists. Each CCD's register at a per-model offset from 0x59800, 4 bytes apart: bit 11 valid, bits 10:0 eighths of a degree above -49 | Linux `drivers/hwmon/k10temp.c`, which LibreHardwareMonitor's `Amd17Cpu.cs` follows; k10temp says the CCD layout "is not confirmed from chip datasheets" |

The probe reads every register once and keeps the channels whose register answered, so a model
without one, or a module that refuses it, leaves that channel out rather than recording a gap
forever. No register is looked up in a table of models, apart from k10temp's CCD offsets and its
Tctl offsets, which the hardware doesn't describe itself.

**Cadence.** Package-wide registers are read every 100 ms without moving the thread, on whatever
core it runs on. The recorder times five reads at the start, round trip through the pipe
included, and reads every second instead if the median takes over 1 ms, as for the AMD and Intel
GPUs. Per-core registers are read once a second: each per-core read moves the thread onto that
core and wakes it if it sleeps, which at 100 ms would change the C-state and power readings the
recorder is there to watch.

**The off switch.** `pawnio = off` in `blackbox.conf` in the data directory keeps the recorder from
opening the driver at all. A file that says anything else is an error, which leaves PawnIO off and
shows the line in `blackbox status`: failing closed means not touching the driver. The service
reads the file in `%ProgramData%\blackbox`, which only administrators can write.

The readings are unverified on real hardware: the machine this was built on has PawnIO installed,
but the build ran without elevation, so the device refused it. What is verified there is that an
unelevated recorder reports `pawnio` absent with the reason and changes nothing else, the off
switch and a malformed settings file, the worker's protocol against stand-ins, and that a device
name Windows doesn't have reads as not installed.

### The ring

`ring.bin` is a preallocated 32 MiB file of 4 KiB blocks:

| Blocks | Holds |
| --- | --- |
| 0 and 1 | Two copies of the header: format version, size, session number and start, the clean-shutdown marker and time, how the session before ended, and the catalog's length and CRC |
| 2 to 17 | The catalog: every channel's id, key, unit and source, and what each source found |
| 18 onwards | The data ring |

Every 250 ms the writer packs the queued samples into new data blocks after the newest and
writes them with one unbuffered, write-through write. Each data block holds a magic number, a
block sequence number, the session, and its frames, each with a frame sequence number, and a
CRC-32C over the whole block. A sample of 70 channels, as on the machine this was built on, takes
a fifth of a block, so a
commit is usually one block and the ring holds about 34 minutes.

Recovery reads every block, keeps those whose CRC holds, and takes the highest sequence number
as the newest. A write torn by a power loss fails its CRC and drops out, leaving the commit
before it. A new session continues the sequence numbers and records whether the session
before it wrote the clean-shutdown marker, and when its last sample was taken.

### Decoding crash evidence

`blackbox decode` reads three kinds of events from the System log with `EvtQuery`: every
WHEA-Logger event, `BugCheck` event 1001 and Kernel-Power event 41. Each event is rendered as
XML with `EvtRender` and read generically: its provider, ID, time and every field under
`EventData` or `UserData` by name, so a new manifest version or an extra field changes nothing.
Its message comes from `EvtFormatMessage` with the provider's metadata. When that fails, as it
does for a driver whose message file is gone, the event keeps its raw fields and the reason. The
`Computer` and `Security` parts are never kept.

No table maps a code to a cause. Each code is named by whatever defines it:

| Evidence | Decoded by |
| --- | --- |
| WHEA `RawData` | The UEFI Common Platform Error Record layout (UEFI Appendix N) and the Windows SDK's `cper.h`: the header, every section descriptor, and the Processor Generic, Microsoft `XPF_MCA_SECTION`, platform memory and PCI Express sections. Any other section, the IA32/X64 processor section included, keeps its type name or GUID and its length. GUID names come from `cperguid.h`. |
| `MCi_STATUS` | Its architectural bits (`VAL`, `OVER`, `UC`, `EN`, `MISCV`, `ADDRV`, `PCC`), Intel's corrected error count and AMD's `Deferred`, `Poison` and `XEC`, by the Intel SDM and AMD APM. The error code in bits 15:0 is decoded by the SDM's encoding: the simple codes and the TLB, memory controller, cache hierarchy, extended memory and bus/interconnect classes with their sub-fields. Nothing is looked up per model. |
| AMD Scalable MCA | `IPID`'s `HardwareID`, `McaType` and `InstanceId` fields, which Windows stores in the MCA section; they name the kind of unit without a per-model table of banks. |
| `ErrorSource` | `WHEA_ERROR_SOURCE_TYPE` in `wheadef.h`, whose comments are the text Event Viewer shows. |
| Bug check | `FormatMessageW` on `ntoskrnl.exe`'s message table, loaded from System32 as a data file. The message ID is the bug check code, so the running kernel names its own codes, new ones included. |
| NTSTATUS | `FormatMessageW` on `ntdll.dll`'s message table, for any bug check parameter that looks like one: 32 bits with both severity bits set. |

Malformed input is an error, never a guess or a panic: a record header shorter than its layout,
a `RecordLength` past the data, or a section outside the record. The event then shows what is
known and why the rest isn't. A section of a known type that is shorter than its layout is left
undecoded with its error, which the summary and `--json` show, and the record's other sections
still decode.

### Fingerprints

Every decoded event has two strings, built only from values that stay the same each time the
same failure happens. Addresses, pointers, times, record numbers and APIC IDs never go in.

The **search string** is what people paste into a search, in the order forums write it:

| Event | Search string | Example |
| --- | --- | --- |
| WHEA machine check | Provider and ID, error source, error code class, `bank N`, `MCi_STATUS` without the bits that change between reports of one error (below), for AMD Scalable MCA the unit's `HardwareID`, `McaType` and `XEC`, vendor, CPU signature | `WHEA-Logger 19 Corrected Machine Check Internal parity error bank 0 MCi_STATUS 0x9000000000010005 GenuineIntel 906ED` |
| WHEA memory | Provider and ID, error source, `Memory`, the UEFI memory error type | `WHEA-Logger 47 Corrected Platform Error Memory Single-bit ECC` |
| WHEA PCI Express | Provider and ID, error source, `PCIe`, port type, vendor and device ID, the Advanced Error Reporting status registers that aren't zero | `WHEA-Logger 17 PCI Express Error PCIe RootPort VendorID 0x8086 DeviceID 0x1901 CorrectableErrorStatus 0x00000001` |
| Other WHEA | Provider and ID, error source, the primary section's type name or GUID, then the Processor Generic section's `ErrorType`, `Operation` and `Level`, each by its UEFI Appendix N.2.4.1 name and only when its validation bit is set, so different firmware-first processor errors stay apart | `WHEA-Logger 18 SCI-based generic error source PROCESSOR_GENERIC_ERROR_SECTION Cache Error Data Read Level 2` |
| Bug check | `BSOD`, code, name, and parameter 1 when it fits in 32 bits | `BSOD 0x1A MEMORY_MANAGEMENT 0x9696` |
| Kernel-Power 41 | The bug check's string when there was one; otherwise `BugcheckCode 0`, then `PowerButtonTimestamp`, `LongPowerButtonPressDetected` and `SleepInProgress` when set | `Kernel-Power 41 BugcheckCode 0 PowerButtonTimestamp` |

Parameter 1 of a bug check is often a subtype, such as `0x9696` for `0x1A` or the exception
code for `0x7E`, and sometimes an address. A kernel address on x64 always has its top 17 bits
set, so the 32-bit test keeps every pointer out without a table of what each code's parameters
mean. Event 1001 and event 41 for one crash give the same strings.

In both strings `MCi_STATUS` drops the bits that change between reports of one error rather
than describe it: `OVER`; on Intel, the corrected error count (52:38) and threshold status
(54:53); and on AMD Scalable MCA, `ErrCoreIdVal` (56) and `ErrCoreId` (37:32), which name the
core that reported an error in a bank several cores share (AMD PPR 55898, Linux's
`MCA_REG__STATUS__ERRCOREID`, rasdaemon's `mce-amd-smca.c`). Two reports of one error then
search and group the same even when the count or the reporting core differs. The summary line
and `--json` keep the register as Event Viewer shows it. An event with no record, read from its
`MciStat` field alone, doesn't say its vendor, so only `OVER` is dropped.

The **grouping key** groups repeats of one failure on this machine. It holds the search
string's values, as `name=value` parts joined by `|`, and two more:

- The processor's signature and microcode revision, which the search string doesn't need but
  which tell repeats on one processor from a changed one. No event records the revision that
  was running when the error happened, so `blackbox decode` leaves it `unknown`. The incident
  database fills it, and a signature the event doesn't give, from the system snapshot of the
  Windows session the event happened in, and leaves it `unknown` for a session the recorder
  didn't run in, since the revision running now may be a later one.
- For memory and PCI Express errors, where the error is: the node, card and module, or the
  device's segment, bus, device and function. They locate the part on this machine, so they
  stay out of the search string.

`blackbox decode` lists each grouping key once at the end, with its count and its first and
last time.

### Capturing events

The capture thread subscribes with `EvtSubscribe` to three channels, each with a filter of its
own, so a channel the account can't read is left out with a warning and the others go on:

| Channel | Providers and IDs |
| --- | --- |
| System | WHEA-Logger, every ID; Kernel-Power 41 and 86; `EventLog` 6006 and 6008; Kernel-General 12 and 13; Kernel-Boot 20; `BugCheck` 1001; volmgr 46, 161 and 162; Display 4101; every `nvlddmkm` event; disk 7, 51, 153 and 154; `stornvme`, `storahci` and `storport` 11 and 129; Ntfs 55, 98 and 140; Resource-Exhaustion-Detector 2004 |
| Application | Application Error 1000; Application Hang 1002; Windows Error Reporting 1001 for `LiveKernelEvent` and `BlueScreen` reports |
| Kernel Plug and Play Device Management | Its event 1011 (surprise removed as failing) |

Kernel-Power 125 and 137 aren't captured: one says a thermal zone was found and the other that
firmware changed memory types across sleep, and neither is a failure.

Each subscription is a pull subscription with a bookmark. The thread reads up to 256 events at a
time from each channel until it reports no more, stores each batch and the channel's new bookmark
in one transaction, and waits on the subscriptions' signals and the stop event, waking at least
once a minute. After a wake that read events it waits a second on the stop event alone, so a
storm commits about once a second, and a stop still ends the wait at once. On the first
start there is no bookmark, so it reads the whole log; after that it starts after the bookmark,
so events logged while the recorder was stopped are read when it starts, and an event read twice
after a crash is stored once, by its channel, record number and time.

Each event is stored whole, as the XML `EvtRender` writes, with its kind, a one-line summary and
its fingerprint: the generic decoders' for WHEA, `BugCheck` 1001 and Kernel-Power 41; the bug
check's for a `BlueScreen` report, so it groups with them; the code Windows names in its own
message table for a `LiveKernelEvent` report, such as `0x141 VIDEO_ENGINE_TIMEOUT_DETECTED`; the
program, module, exception and offset for an application crash; and the provider and ID for the
rest, with the message as the summary. Windows Error Reporting logs a queued report again each
time it retries sending it (this machine's Application log holds 10,034 kernel report events for
26 reports), so only the first event of each report ID is kept, and a repeat is skipped before
its message is formatted. When the first event of a report has rolled out of the log, the oldest
repeat left gives the report its time.

The thread runs in background mode (`THREAD_MODE_BACKGROUND_BEGIN`), so Windows gives its
processor time and disk writes the lowest priority, and it holds nothing the sampler or the
writer waits for: a storm of events slows only the capture. The first start on this machine read
about 14,000 events in 2 seconds, during which the sampler's interval stayed at or below
100.7 ms and no sample was dropped. A storm that outruns the thread waits in the event log, and
the bookmark makes sure it is read later. When the database refuses a write, the thread keeps
the events, up to 100,000, and tries again at its next wake.

### How a session ended

When the recorder starts, and again whenever events arrive that tell how a session ended, the
capture thread classifies every boot it hasn't settled. Each Kernel-General 12 event is a boot,
at its `StartTime`. The events between the boot before and this one are the session that ended,
and the events of this boot's first 30 minutes are what Windows said about it. A fixed decision
tree over the ways Windows ends a session decides the class, in this order:

1. Kernel-Power 86 in the boot's first 30 minutes, where Windows logs it after a critical
   shutdown, or in the session that ended past its own first 30 minutes, since one there is
   about the session before: a thermal shutdown, whether or not the shutdown was clean.
2. No Kernel-Power 41, no 6008, and Kernel-Boot 20 doesn't say `LastShutdownGood` is false: if
   Kernel-General 13 or 6006 came before the boot, or `LastShutdownGood` is true, Windows shut
   down cleanly and there is no incident. If nothing says either way, the boot is left
   unclassified, as for the oldest boot in a log that has lost the events before it.
3. A bug check code from Kernel-Power 41 or `BugCheck` 1001: `0xE2` is a manual crash and
   `0x1C8` a power button bug check; otherwise volmgr 161 or 46 means no dump, volmgr 162 or
   `BugCheck` 1001 a dump, and none of them no dump. A `BlueScreen` report is no evidence: on
   this machine Windows Error Reporting logs a queued report again every few hours and within a
   minute of every boot, so once the original event is gone a re-log would give a new boot an
   old crash's code. Kernel-Power 41 and `BugCheck` 1001 carry the code of a fresh crash.
4. `PowerButtonTimestamp` or `LongPowerButtonPressDetected` in Kernel-Power 41: a held power
   button, at the time Windows saw it.
5. Anything else stopped with no word from Windows. The gap from the last sign of life to the
   boot decides: 2 minutes or less is a hard reset or power loss, since a restart takes most of
   a minute and a user who noticed a freeze takes longer. More than that, up to an hour, is
   `silent then reset`: the machine went silent, then was reset, or lost power and was switched
   back on minutes later, which Windows can't tell apart. Past an hour the machine may as well
   have been off, so it is a hard reset or power loss again, with the gap in the reasons. When
   Kernel-Power 41's `SleepInProgress` is set, the reasons and summary say the gap includes
   time asleep.

The last sign of life is the recorder's newest durable sample, when the recorder ran in that
session and stopped without its marker; otherwise `EventLog` 6008's last-alive time. Windows
writes that stamp at most once a minute, and it reaches the disk with the registry, minutes
late: in a Hyper-V guest a 14-minute session ended with the stamp still at the session's start,
though the recorder's samples ran until 4 seconds before the boot. A stamp can only be earlier than the real stop, so a gap within 3 minutes of it still
proves a sudden stop, but a longer one is no evidence of a silence: such a session is a `hard
reset or power loss`, and its reasons say a freeze can't be told from a sudden stop. Only the
recorder's samples make a `silent then reset`. The gap is recorded either way. When the recorder's previous session stopped without its marker after the running Windows
session started, Windows didn't restart, and the incident is `recorder stopped` instead: its
process was killed or crashed.

Every unexpected end is one incident, keyed by its boot, holding the events the tree read, so a
blue screen's Kernel-Power 41, `BugCheck` 1001 and volmgr 162 are one incident, and the
failures logged in the 10 minutes before the last sign of life. `BugCheck` 1001 comes once
Windows has read the dump, which can be minutes after the boot, so a boot's verdict and incident
are replaced as evidence arrives until the boot is 30 minutes old or the next boot has come.

### Failures Windows survived

A captured hardware error, live kernel report, display driver event, storage error or warning,
application crash or hang, resource exhaustion or failing device is an incident of its own, with
no restart. An event of the same class and grouping key less than 30 minutes after an open
incident's last event counts in it, so a storm of one failure, such as the 1,318
`nvlddmkm` 13 events of 2026-10-22 14:29 on this machine, is one incident with a count.

### System snapshots

The capture thread takes a snapshot when the recorder starts, without a driver or elevation:

| Values | From |
| --- | --- |
| Processor name, vendor, signature and loaded microcode revision | `HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0`: `ProcessorNameString`, `CPU Family Model Stepping` (or `Identifier`), `Update Revision` |
| Firmware vendor, version and date, and the board | `HKLM\HARDWARE\DESCRIPTION\System\BIOS` |
| Each memory module's maker, part number, size, rated and configured speed | SMBIOS type 17 structures from `GetSystemFirmwareTable('RSMB')`, by DMTF DSP0134 |
| Each display adapter's and storage controller's name, driver version and date | The numbered subkeys of the display adapter, `SCSIAdapter` and `HDC` class keys, `{4d36e968-e325-11ce-bfc1-08002be10318}`, `{4d36e97b-e325-11ce-bfc1-08002be10318}` and `{4d36e96a-e325-11ce-bfc1-08002be10318}` |
| Each internal drive's model and firmware revision, leaving out USB drives and file-backed virtual disks, which come and go and renumber the drives | `IOCTL_STORAGE_QUERY_PROPERTY` on each `\\.\PhysicalDriveN`, with no access rights |
| The Windows build and version | `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion` |

A snapshot is a set of dotted keys and values, such as `gpu.0000.driver`, so two snapshots
compare without code that knows what each key means. An incident points at the snapshot of the
Windows session it happened in, and `show` lists what changed since the incident before it that
has one. A session runs from one boot's Kernel-General 12 `StartTime` to the next, and a
snapshot belongs to the session its time taken falls in, since both are wall-clock readings. The
boot time a snapshot reads, its time less the tick count, moves with each clock correction
since the boot, more than ten seconds over two weeks on this machine, so it only marks a boot
the store holds no Kernel-General 12 for. Serial numbers aren't read. SMBIOS's rated speed is
the module's JEDEC speed; an XMP profile, such as the 3600 in this machine's
`F4-3600C18-32GVK`, isn't in SMBIOS.

### The incident database

`blackbox.db` is a SQLite database with these tables:

| Table | Holds |
| --- | --- |
| `bookmarks` | Each channel's bookmark, as `EvtRender` writes it |
| `events` | Each captured event: channel, record number, time, provider, ID, level, kind, report ID, summary, fingerprint and XML |
| `snapshots`, `snapshot_items` | Each system snapshot: when, the boot it was taken in, and its keys and values |
| `incidents` | Each incident: class, first and last time, count, summary, fingerprint, the reasons for its class, the boot and gap for an unexpected end, its snapshot, and whether its samples are still to be copied |
| `incident_events` | Which events each incident holds |
| `incident_samples` | The ring's frames of the 5 minutes before each incident, at 100 ms, and their channels: about 2.6 MB an incident with 70 channels. A program's crash or hang gets none, so the common incidents don't grow the database by gigabytes over a year. |
| `boots` | Each boot classified, whether its verdict is settled, and how the recorder's session before it ended |
| `archived_files` | Each file the crash archive knows: its kind, SHA-256, size, time, where Windows kept it, where its copy is, or why it has none |
| `archive_sources` | Each path the archive has read, with the size and time it had, so an unchanged file isn't read again |
| `incident_files` | Which archived files each incident holds |
| `dump_analyses` | What the debugger found in each copied dump, or why it found nothing |

`PRAGMA user_version` holds the schema version, 3. A writer creates the schema in a new
database, and brings an older one up to date in one transaction: version 2 adds the four archive
tables, and version 3 adds to `boots` how the recorder's session before each boot ended, so a
boot classified again after the recorder restarts, as a second crash within the 30 minutes a
verdict stays open makes it, keeps the recorder's last sign of life instead of falling back to
Windows' last-alive stamp. A database at a newer version is refused, never changed, and a reader
refuses one the recorder hasn't created the schema in. A reader opens a version 1 or 2 database
as it is, and shows a version 1 database's incidents without archived files.

Retention is a year: an incident goes with its events and samples a year after its last event,
and an event no incident holds a year after it was logged. An archived file's link goes with its
incident; the file's record and copy stay until the budget evicts the copy. Samples are copied from the ring when an incident is found within the ring's
reach: for the end of the previous session, from the ring as it was before the recorder started
again; for a failure while recording, once the ring holds the incident's time. A day of 1-second
averages is left for later.

The database is a file in the data directory like the ring and the log, but SQLite opens its
files by name, not through a checked handle. So before SQLite opens it, the database gets the
same treatment as the ring and the log, and a journal file beside it, such as
`blackbox.db-journal`, that a trusted owner doesn't own is replaced by an empty one, which SQLite
reads as no journal; a journal planted before the directory was secured could otherwise be
replayed into the database. Users can't add files to the protected directory, so nothing can be
swapped in between the checks and SQLite's open. Readers open it read-only.

### Checking that a crash leaves evidence

`blackbox doctor` reads the values that decide whether a bug check or a freeze leaves a dump,
and decides each check in `blackbox_core` from them, so every verdict is tested from given
values:

| Check | Read from |
| --- | --- |
| Dump type, restart, `AlwaysKeepMemoryDump`, `MinidumpsCount`, dump paths, dedicated dump file | `HKLM\SYSTEM\CurrentControlSet\Control\CrashControl`, as Microsoft's "Memory dump file options" documents it |
| Room for the dump | `DedicatedDumpFile` and `DumpFileSize`; `ExistingPageFiles` and `PagingFiles` under `Session Manager\Memory Management`; each page file's size from its directory entry; installed memory from `GlobalMemoryStatusEx`; the kernel's pools from `GetPerformanceInfo` |
| Last crash dump | The newest bug check incident in `blackbox.db` and whether a volmgr 161 or 46 event belongs to it |
| Crash key | `CrashOnCtrlScroll` under each of `kbdhid`, `i8042prt` and `hyperkbd`'s `Parameters`, and `Dump1Keys` and `Dump2Key` under their `crashdump` keys |
| Service, recorder, debugger, free space | The service control manager, the ring's newest sample and its writer lock, the debugger search below, `GetDiskFreeSpaceExW` on the dump's volume |
| PawnIO CPU sensors | `blackbox.conf`, then the same steps the recorder takes to open the PawnIO sources: opening the device and, when that works, starting a worker and reading its handshake, after which the worker is stopped. Without elevation the device refuses the open, which is expected, since the service runs as SYSTEM |

A complete dump needs a page file of memory plus 257 MiB, as Microsoft's page file sizing guide
says. A kernel or automatic dump needs room for the kernel's memory, which no API reports before
a crash. The check once compared the page file with twice the kernel's paged and nonpaged pools,
and that passed a 9.5 GiB page file on a machine with 64 GiB of memory and 2.2 GiB of pools whose
crash key dump then stopped at 40%, 7.4 GiB in, with volmgr 161 at the next boot. The pools are
only part of what a kernel dump holds. So a kernel or automatic dump now passes only with room for
memory plus 257 MiB, the most any dump can hold; less warns, and less than the pools fails. A
system-managed page file grows only after a crash whose dump didn't fit, losing that crash's
dump, so it warns too.

The fix is a dedicated dump file, which backs the dump in place of the page file and pages
nothing: `DedicatedDumpFile` names it and `DumpFileSize` sets its size in MiB, and Windows
creates it at the next boot. `--fix` puts it at the root of the drive of `DumpFile`, as
`DedicatedDump.sys`, sized memory plus 257 MiB, and only when that drive has twice that free:
Windows copies the dump out of it into `DumpFile` at the boot after a crash, and Microsoft's
KB957517 says that copy fails on one volume with less free than twice memory. A dedicated dump
file left to Windows' size, with `DumpFileSize` unset or 0, warns, since Windows sizes it as it
would a page file. One already set on another drive is left for you to resize, with the size to
set, since `doctor` reads only the free space of the dump's drive. The check counts the file at its
size on disk, not the size `DumpFileSize` asks for: Windows creates the file only at boot, so until
the restart after `--fix` a dump still goes through the page file, and the check warns with
"restart Windows".

The settings only predict a dump. The last crash dump check reads what happened: the newest bug
check incident, and the volmgr 161 or 46 event Windows logs at the next boot when it couldn't
write the dump in full. That fails while the room is short, and warns once the room is fixed,
since only the next crash shows the fix works. `show` marks a `MEMORY.DMP` of such an incident
incomplete, since the debugger reads a cut-off dump without saying so.

`Dump2Key` is an index into the keyboard drivers' `keyToScanTbl`, which Microsoft prints in
"Forcing a system crash from the keyboard"; `blackbox_core` holds that table as printed, and names
each scan code as Microsoft's keyboard scan code specification does, with a value whose top bit is
set read as the `E0`-prefixed code. Index 15 is scan code `0x0E`, Backspace, and index 124 is
`SysRq`, which the table leaves 0.

`doctor --fix` changes only `CrashDumpEnabled` (to automatic, when it is none, small or
undocumented), `MinidumpsCount` (to 50, when Windows keeps its default 5 or fewer),
`AlwaysKeepMemoryDump` (to 1), `DedicatedDumpFile` and `DumpFileSize` (as above, when the room for
the dump is short) and, with `--crash-key` when no driver has a crash key configured,
`CrashOnCtrlScroll` 1 for `kbdhid` and `i8042prt`. With `--crash-key COMBO` it sets `Dump1Keys` and
`Dump2Key` under the `crashdump` key of `kbdhid` and `i8042prt` to the combination, whatever they
hold, and `CrashOnCtrlScroll` 0 where it is on, since Microsoft says a custom combination needs it 0
or absent; it skips a value that already holds what it should, and writes the `crashdump` values
before `CrashOnCtrlScroll`, so a write that fails part way leaves the old key working. It writes the
`crashdump` values for right Ctrl + Scroll Lock too, rather than `CrashOnCtrlScroll` 1, so a named
combination always takes the same path. `RegSetKeyValueW` creates a missing `crashdump` key, as
Microsoft documents for its subkey parameter, and `--undo` removes only the values, so a `crashdump`
key `--fix` created stays, empty. It needs elevation, prints each change with the value it replaces,
asks on the console unless `--yes`, writes the replaced values to `doctor-undo.txt` before the first
change, and reads each value back after setting it. It sets `DedicatedDumpFile` only when it isn't
set, so the record holds numbers alone, and `--undo` removes it again and names the file, which
Windows leaves on disk. A second `--fix` keeps the value the first one replaced, so `--undo` returns
to what was there before either. `--undo` sets each value back, or removes one that wasn't set, then
renames the record to `doctor-undo.undone.txt`. It refuses a record that names any value but these,
so it changes nothing `--fix` couldn't have: under the keyboard drivers, only `CrashOnCtrlScroll`
under the `Parameters` key and `Dump1Keys` and `Dump2Key` under the `crashdump` key of `kbdhid` and
`i8042prt`. Microsoft says each of these values takes effect at the next restart.

### The crash archive

The archive runs on a thread of its own in background mode, beside the capture thread, and
shares nothing with the sampling and the ring writes but the stop event. The capture thread wakes
it once the database is ready and whenever it saves a `BugCheck` 1001, volmgr 162, `BlueScreen`
or `LiveKernelEvent` report event; it also looks again every 30 minutes, since Windows Error
Reporting moves reports from its queue to its archive. Each pass:

1. Lists the files Windows keeps, as `doctor`'s settings name the folders: the `.dmp` files in
   `MinidumpDir`, those in `LiveKernelReports` (or `LiveKernelReportsPath`) and its folders, every
   file of each `Kernel_*`, `LiveKernelEvent*` and `BlueScreen*` folder under
   `%ProgramData%\Microsoft\Windows\WER\ReportQueue` and `ReportArchive`, and `DumpFile`.
   `%SystemRoot%` is read from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`, not the
   environment. Links are never followed. Users can create folders under `ReportQueue` and
   `ReportArchive`, so a report folder or file not owned by SYSTEM, `TrustedInstaller` or
   Administrators is left out, and can't fill the archive or push real dumps out of it.
2. Skips a path read before with the same size and time, without opening it.
3. Copies each other file of 512 MiB or less into a folder named for its report or the folder
   Windows keeps it in, hashing it with SHA-256 as it copies. The copy is written under a
   `.partial` name, and a pass removes `.partial` files a crash left. A file whose size or time
   changed since the scan, which Windows is still writing, loses its copy and waits for a later
   pass. A file whose hash the
   archive holds already keeps only its path, and its partial copy is deleted; only new contents
   are renamed into place, taking the hash's first 8 digits before the extension when the name
   is taken. `MEMORY.DMP` and larger files are
   recorded by size, time and the SHA-256 of their first 64 MiB, which holds the dump's header
   with its bug check and time, without a copy.
4. Links each archived file to its incidents: those holding a `BugCheck` 1001 whose dump path
   names it, or a Windows Error Reporting event whose `AttachedFiles` names it or whose
   `StorePath` ends with its report folder's name, wherever the folder has moved. A small dump or
   `MEMORY.DMP` no event names goes with the bug check whose next boot started at most 30 minutes
   before Windows wrote it.
5. Deletes the oldest copies, by the time Windows wrote them, past 2 GiB in all, keeping their
   records so they aren't copied again. Windows' files are only read.

The archive folder gets an access list of its own, SYSTEM and Administrators only, since dumps
hold kernel memory; the rest of the data directory stays readable by users. In a data directory
given with `--data-dir`, it keeps the access its directory gives it.

### Dump analysis

After each pass the archive thread runs the console debugger on each copied `.dmp` not analyzed
yet, one at a time: the small dumps, the live kernel dumps, and a dump a kernel report folder
holds, which may be the only copy left:

```text
cdb -z <dump> -y srv*<data dir>\symbols*https://msdl.microsoft.com/download/symbols -c "!analyze -v; lmv; q"
```

The debugger runs in a child process created at below-normal priority with no window, in the
symbol cache folder, so it reads no `ntsd.ini` from blackbox's current directory, and is
killed after 5 minutes, or at once when the recorder stops. A run that is stopped or times out,
or whose `FAILURE_BUCKET_ID` starts with `WRONG_SYMBOLS`, the debugger's mark of an analysis on
the wrong symbols, as when the symbol server can't be reached, isn't saved, so the next pass runs
it again: at the next start, every 30 minutes, and when a crash event arrives. A dump the
debugger can't read is saved as failed and not run again. `cdb.exe` is the newest x64 WinDbg package Windows records under
`HKLM\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\PackageRepository\Packages`,
whose `Path` holds `amd64\cdb.exe`, and only when its real path, every link followed, is inside
a `Microsoft.WinDbg_*_x64__8wekyb3d8bbwe` folder under `%ProgramFiles%\WindowsApps`; blackbox
then runs that resolved path. The service runs it as SYSTEM, and with Developer Mode on a user
can register a package of their own under WinDbg's name at a folder or link they control, while
only `TrustedInstaller` can change `WindowsApps`. The Windows SDK's debugger isn't used: a check
that accepted debuggers elsewhere under `Program Files` could be passed, since some folders there
are writable by every user. The debugger is looked up again before each analysis pass, so a
WinDbg update, which removes the old version's folder, doesn't stop analysis. blackbox installs nothing. A user-mode
dump took 8 seconds on this machine with a
cold symbol cache, downloading 100 MB of symbols; kernel dumps haven't been timed, since reading
them needs elevation. Downloading symbols tells Microsoft's symbol server the names
and build IDs of the modules in the dump, and nothing else blackbox does goes off the machine.

The output is read generically: each `KEY: value` line of `!analyze -v` by its key, and the
symbol after the last ` : ` of each `STACK_TEXT` frame, so no address goes in; a line there
without one, such as a warning about the unwind, is no frame. It keeps
`BUGCHECK_CODE` and `BUGCHECK_P1` to `P4`, `EXCEPTION_CODE_STR`, `FAILURE_BUCKET_ID`,
`MODULE_NAME`, `IMAGE_NAME`, `IMAGE_VERSION` (or `lmv`'s `File version` of the module when
`!analyze` leaves it out), `PROCESS_NAME`, `SYMBOL_NAME` and the top 10 frames. An incident's
search string gains its first analyzed dump's failure bucket, then its module and version, each
left out when it holds a run of 12 or more hexadecimal digits, which an x64 address always has
and a status code such as `80000003` doesn't. They are added when the
incident is read, not stored, since a boot's incident is rewritten as late evidence arrives.
The grouping key stays the stored one, which groups the incidents, and `show` prints the dump's
parts on a line of their own, `From the dump:`, beside it.

### What needs administrator rights

| Needs elevation | Works without |
| --- | --- |
| Reading `C:\Windows\Minidump`'s files, `LiveKernelReports`, the kernel report folders' contents and `MEMORY.DMP`; `doctor --fix` and `--undo`; `analyze` on a dump in a Windows folder | `doctor`'s checks; listing `Minidump` and the report folders' names; `analyze` on a dump the account can read |

The service runs as SYSTEM, so it archives everything. `blackbox run` from a prompt that isn't
elevated archives what it can read, and logs one warning per pass that names what it couldn't.

## Decisions

### Rust, with all unsafe code in one crate

The recorder runs as SYSTEM all the time, so it should be small, have no garbage-collection
pauses, and keep its unsafe code where review can find it. `blackbox_win` holds every FFI call;
the logic in `blackbox_core` is safe and tested without Windows.

### ADL for AMD GPUs, not ADLX

AMD's newer ADLX library exposes its C interface as COM-style objects: a system object, GPU
lists and metrics services, each reached through a table of function pointers whose order the
binding must copy exactly, where one slot out of place calls the wrong function. ADL's
`ADL2_New_QueryPMLogData_Get` is one plain C function that fills one fixed 2,052-byte structure
with every Overdrive 8 sensor, from the same driver, and is what LibreHardwareMonitor reads on
current Radeon cards. It covers the Radeon VII, the RX 5000 series and later. On an older card
it gives nothing, the source records only the memory in use, and `d3dkmt` still records the
temperature.

### `windows-sys` for the bindings

`windows-sys` gives raw function and type declarations with no wrappers, which is all an FFI
layer that wraps each call itself needs, and it builds faster than `windows`. `windows-service`
already depends on `windows-sys` 0.61, so using the same version keeps one copy in the build.
None of the APIs used here is COM, which is what the `windows` crate adds most.

### clap's builder API

trellis doesn't trust macros that write lint levels over the code passed to them, which clap's
derives do, so the parser uses `Command` and `Arg`. It also avoids `value_parser!`, whose
expansion imports a hidden prelude, and names the parsers directly, such as
`RangedU64ValueParser`.

### One block per commit, never rewritten

Rewriting a partly filled block in place would let a torn write destroy samples an earlier
commit had made durable. Writing each commit into fresh blocks costs some space, since a
commit rarely fills its block, and in exchange a torn write can only lose the commit it was
writing. At 4 KiB every 250 ms the ring writes about 0.5 TB a year, under 0.05% of the
SN770's 1,200 TBW rating a year.

### Write-through without flushes

The file is opened with `FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH`, which Microsoft
recommends over `FlushFileBuffers` after every write. The file is zero-filled when it is
created and its timestamps are frozen, so a commit never changes the file's metadata. Whether a
drive honors write-through on power loss can only be proved by pulling the plug.

### One recorder per ring

A recorder opens the ring denying other writers, so a second recorder can't open it, and holds
an exclusive lock on one byte far past the ring's end. `status` asks for a shared lock on that
byte and lets go of it at once: refused means a recorder is writing. The lock belongs to the
ring itself, so no other user can take it first under another name, as one could with a named
mutex, and Windows lets go of it when the recorder's process ends, however it ends. A recorder
that finds the lock taken keeps trying until 100 ms have passed, which waits out `status`; its
last wait can end up to one Windows timer tick late, about 16 ms. Asking whether a writer has
the ring by opening it with a sharing mode that conflicts would also conflict with a recorder
starting at that moment, so `status` opens the ring only sharing it with writers. A
program that holds the ring open denying writers, or holds the shared lock, before a recorder
starts still stops it, as any file a writer needs can be held; the recorder then fails, saying
another program has the ring open, rather than that another recorder is writing it.

### The data directory

The service records into `%ProgramData%\blackbox`, created with an access list that lets only
SYSTEM and Administrators write, and refused if it exists with another owner or as a link, or if
the directory above it is owned by anyone but SYSTEM, `TrustedInstaller` or Administrators. Both
`%ProgramData%` and `%ProgramFiles%` come from Windows's known folders, not from the environment
variables, which a user can set for their own elevated prompts too. On every start the service
replaces the directory's access list with that one again, which Windows passes on to each file
that inherits from it, and refuses to start when it can't. Before it opens the ring or the
log, it looks at who owns what is at that name, without following a link. A file that SYSTEM,
`TrustedInstaller` or Administrators owns is kept, refused if it is a link or has a second name,
and given the directory's access list on its open handle. Only an administrator can have given
such a file an access list of its own, since under `%ProgramData%` users may only add to
directories. Setting the list again stops any handle opened after that from getting more than
the list allows, but a handle someone opened earlier keeps the rights it was opened with. A file
or link anyone else owns, such as one planted before the directory was secured, is replaced by a
new empty file owned by Administrators, and so are a file whose access list leaves SYSTEM out, so
that its owner can't be read, and a link to a directory: the new file is created under a random
name and renamed over the old one by handle, with POSIX semantics. Resetting the owner and access list of the
planted file would not be enough, since a handle its planter opened earlier keeps the rights it
was opened with, including the right to grant access again. After the replacement such a handle
still works, but on a file that no longer has a name, so nothing written through it reaches the
service's files. A replaced ring starts empty, since nothing in it can be trusted, and the
service logs each replacement. A planter who holds the file open without sharing deletion stops
the replacement, so the service refuses to start, with that file untouched, until they close it.
A directory at that name is refused the same way, since nothing can be renamed over it. A crash
between creating the new file and renaming it leaves the new file under its random name, so on
every start the service removes any file of that exact form, the ring's or the log's name, a dot,
16 lowercase hexadecimal digits and `.new`, from the data directory.
The log is opened denying other writers. The service writes there as SYSTEM, so a directory
or file a user could change would let them redirect those writes. Recording there from a prompt
needs elevation for the same reason; `--data-dir` or `BLACKBOX_DATA_DIR` records anywhere else
without it, and leaves the files' access as it is.

### The installed executable

`install` copies the running executable to `%ProgramFiles%\blackbox\blackbox.exe`, a directory
given the same access list as the data directory and under the same checks, and registers that
copy as the service. A `LocalSystem` service that ran a file in a user's directory, such as where
`cargo install` puts it, would run whatever that user put there with SYSTEM's rights. The
service restarts 5 seconds after every failure, whether the process crashed or stopped with an
error.

### The event log

A failure the service can't write to its own log, such as a data directory it can't secure or
a log it can't open, goes to the Windows Application log under the source `blackbox`. `install`
registers that source with `%SystemRoot%\System32\netmsg.dll` as its message file, whose message
3299 shows the text it is given, and every Windows has it. `uninstall` removes the source.

### Local time

`status` and `tail` show each time at the offset from UTC that local time had at that moment,
converted by Windows from its time zone and its daylight saving rules for that year, so samples
recorded before a daylight saving change keep their own hour.

### roxmltree for event XML, and a JSON writer of its own

`EvtRender` gives named fields only as XML. roxmltree reads it: it has one dependency
(`memchr`), refuses DTDs by default, and builds its tree without recursion, so a damaged string
can't exhaust the stack. The core crate's JSON writer prints the few values `decode --json`
needs. It writes 64-bit registers as hexadecimal text because JSON readers lose digits past
2^53. The updater uses `serde_json` in the binary crate to read GitHub's release metadata and
the signed file list.

### SQLite through rusqlite, built in

The incident database needs transactions that survive a crash, indexes over times and keys,
and readers in other processes while the service writes, which SQLite gives in one file.
`rusqlite` with its `bundled` feature compiles SQLite into the program, so it runs on every
Windows without a DLL to find, and it needs no derive macro. Its rollback journal, the default,
lets an unelevated reader open the database read-only in a directory it can't write, which
write-ahead logging's shared-memory file would not. Its MIT license and SQLite's public domain
dedication are both accepted already.

### A worker process for driver reads, not a thread

A driver call that never returns can't be abandoned from inside the process that made it, and a
thread stuck in the kernel can keep its process from exiting. A worker process separates that from
the recorder: the recorder kills the worker and goes on, and the job object ends the worker if the
recorder dies. Plain text over pipes costs a few tens of microseconds per read, and it keeps the
protocol readable when debugging.

### Stable channel ids

Hashing the key gives every channel a fixed id without a registry, so frames from an earlier
session still decode when the catalog changed, such as after a GPU was swapped. A source with a
channel whose key hashes like another's is left out, and `blackbox status` shows it as failed
with the reason.

### The console debugger for analysis

`!analyze -v` is Microsoft's own triage, with the failure bucket that other reports of a crash
share, and no library reimplements it. Running `cdb.exe` from an installed WinDbg keeps the
debugger out of the program: Microsoft's redistribution terms for `dbgeng.dll` are unclear, and a
child process that hangs or crashes on a damaged dump takes nothing else down and can be killed.
Its text output is read by key, so a new `!analyze` field changes nothing.

### SHA-256 through `sha2`

The archive deduplicates by content, which needs a hash no one can collide on purpose, since
users can put files in the error report folders it reads. `sha2` is RustCrypto's pure-Rust
SHA-256, and it and its dependencies are under MIT or Apache-2.0, which `deny.toml` accepts
already. It brings no proc macro.
