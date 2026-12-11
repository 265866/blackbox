# PawnIO module source

These are the sources of the three signed PawnIO modules blackbox carries, `../IntelMSR.bin`,
`../AMDFamily17.bin` and `../LpcIO.bin`, copied byte for byte from the PawnIO.Modules repository. They are here
because the modules are licensed under the GNU Lesser General Public License, version 2.1 or
later, and blackbox distributes them; the license text is `../COPYING`.

- Upstream: <https://github.com/namazso/PawnIO.Modules>
- Tag: `0.2.12` (annotated tag object `34be4e1f320b8ae69be6f3172bb62f2ace3f36d3`)
- Commit: `40a95f0c812b09f78e05b2d5aa4614cbcef67b0a`
- Release with the signed binaries:
  <https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12>

| File | Upstream path |
| --- | --- |
| `IntelMSR.p` | `IntelMSR.p` |
| `AMDFamily17.p` | `AMDFamily17.p` |
| `LpcIO.p` | `LpcIO.p` |
| `include/pawnio.inc` | `include/pawnio.inc`, which includes the five below |
| `include/core.inc` | `include/core.inc` |
| `include/util.inc` | `include/util.inc` |
| `include/ntstatus.inc` | `include/ntstatus.inc` |
| `include/native.inc` | `include/native.inc` |
| `include/extra.inc` | `include/extra.inc` |

The upstream CI builds each module with the Pawn compiler 4.1.7152, from this directory:

```sh
pawncc IntelMSR.p -iinclude -C64 '-;+' '-(+' -p
pawncc AMDFamily17.p -iinclude -C64 '-;+' '-(+' -p
pawncc LpcIO.p -iinclude -C64 '-;+' '-(+' -p
```

The PawnIO driver's official build loads only modules signed by its author, so a module built
from these sources runs only on a PawnIO build without signature checks. blackbox ships the
signed release files unchanged and never builds these sources.
