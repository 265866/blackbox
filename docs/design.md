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

This version records driverless sources into a disk ring. Event log subscriptions, the ETW
buffer that lands in crash dumps, the driver-based sensors and the incident database come
later.

## Architecture

Three crates, each with one job:

| Crate | Owns |
| --- | --- |
| `blackbox_core` | The data shapes, the sampling schedule, the recorder's threads, the ring format, its writer and its recovery reader, and the `status` and `tail` reports. It makes no Windows calls, so every part runs in tests against stand-ins. |
| `blackbox_win` | Every Win32 and FFI call, and the only crate allowed unsafe code: the sensor sources, the ring file, the timers, Ctrl+C, elevation, the data directory's access rights and the service. It implements the traits `blackbox_core` defines. |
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
fast lane (100 ms timer) ── reads fast sources ─┐
                                                ├─> board of latest values ─> sample ─> queue
slow lane (1 s timer) ──── reads slow sources ──┘                                         │
                                                                                          v
writer (250 ms timer) ── commits queued samples to the ring, write-through ───────────────┘
```

The fast lane never waits on the disk or on a slow source. The NVMe health query runs on the
slow lane, so a storage stall that blocks it can't delay a sample, and a stalled write blocks
only the writer while samples queue for up to a minute.

Each lane waits on a high-resolution periodic waitable timer and a shared stop event. Ctrl+C,
the service's stop and preshutdown requests, and `run --duration` all signal that event, and
the writer then commits what is queued and writes the clean-shutdown marker.

### Sources

| Source | Lane | Channels | Notes |
| --- | --- | --- | --- |
| `pdh` | fast | CPU package, core, graphics and DRAM power from the Energy Meter (RAPL); CPU frequency, utility, limit flags, DPC and interrupt time; per-processor frequency; disk latency and queue | English counter names, so any display language works. Collecting these costs about 0.35 ms a tick, most of the recorder's CPU time. |
| `pdh-slow` | slow, 1 s | Memory commit, commit limit and available memory | A second query, so the fast one stays small |
| `nvml` | fast | Per NVIDIA GPU: temperature, power, graphics, SM and memory clocks, utilization, performance state, clock-event reasons | `nvml.dll` loaded from System32 only |
| `nvml-slow` | slow, 1 s | Fan speed, PCIe link generation and width | These calls cost about 0.5 ms each |
| `d3dkmt` | fast | Per adapter: temperature, power as a share of its limit, fan speed, memory clock | Vendor-neutral; the summary GPU temperature when NVML is absent |
| `nvme` | slow, 10 s | Per NVMe drive: composite and sensor temperatures, spare, wear, unsafe shutdowns, media errors | Health log page 02h through `IOCTL_STORAGE_QUERY_PROPERTY`, with no access rights |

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

### The data directory

The service records into `%ProgramData%\blackbox`, created with an access list that lets only
SYSTEM and Administrators write, and refused if it already exists with another owner or as a
link. The service writes there as SYSTEM, so a directory a user could change would let them
redirect those writes. Recording there from a prompt needs elevation for the same reason;
`--data-dir` or `BLACKBOX_DATA_DIR` records anywhere else without it.

### Stable channel ids

Hashing the key gives every channel a fixed id without a registry, so frames from an earlier
session still decode when the catalog changed, such as after a GPU was swapped. Two keys that
hash alike are refused when the recorder starts.
