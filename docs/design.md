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
- Never make the machine less stable. The recorder reads only sources that need no third-party
  driver, and a source that fails is retried, never fatal.
- Run as a Windows service that starts with Windows, and in the foreground for testing.

This version records driverless sources into a disk ring, and decodes on demand the crash
evidence Windows writes to the System log. Event log subscriptions, the ETW buffer that lands
in crash dumps, the driver-based sensors and the incident database come later.

## Architecture

Three crates, each with one job:

| Crate | Owns |
| --- | --- |
| `blackbox_core` | The data shapes, the sampling schedule, the recorder's threads, the ring format, its writer and its recovery reader, the `status` and `tail` reports, and the crash evidence decoders and fingerprints. It makes no Windows calls, so every part runs in tests against stand-ins. |
| `blackbox_win` | Every Win32 and FFI call, and the only crate allowed unsafe code: the sensor sources, the ring file, the timers, Ctrl+C, elevation, the data directory's access rights, the service, the event log reader and Windows' message tables. It implements the traits `blackbox_core` defines. |
| `blackbox` | The command line. It parses arguments and wires the two crates together. |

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
| `d3dkmt` | 100 ms | Per adapter: temperature, power as a share of its limit, fan speed, memory clock | Vendor-neutral; the summary GPU temperature when NVML is absent |
| `nvme` | 10 s | Per NVMe drive: composite and sensor temperatures, spare, wear, unsafe shutdowns, media errors | Health log page 02h through `IOCTL_STORAGE_QUERY_PROPERTY`, with no access rights |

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
  which tell repeats on one processor from a changed one. The microcode is `unknown` for now:
  no event decoded so far records the revision that was running when the error happened, and
  the revision running now may be a later one.
- For memory and PCI Express errors, where the error is: the node, card and module, or the
  device's segment, bus, device and function. They locate the part on this machine, so they
  stay out of the search string.

`blackbox decode` lists each grouping key once at the end, with its count and its first and
last time.

## Decisions

### Rust, with all unsafe code in one crate

The recorder runs as SYSTEM all the time, so it should be small, have no garbage-collection
pauses, and keep its unsafe code where review can find it. `blackbox_win` holds every FFI call;
the logic in `blackbox_core` is safe and tested without Windows.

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
can't exhaust the stack. `--json` prints a few decoded values, which a small writer handles
without a serialization framework; serde would need a derive macro, which trellis allows only
after a rule change. The JSON writer prints 64-bit registers as hexadecimal text, since JSON
readers lose digits of numbers past 2^53.

### Stable channel ids

Hashing the key gives every channel a fixed id without a registry, so frames from an earlier
session still decode when the catalog changed, such as after a GPU was swapped. A source with a
channel whose key hashes like another's is left out, and `blackbox status` shows it as failed
with the reason.
