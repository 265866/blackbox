# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.5.0](https://github.com/265866/blackbox/compare/v0.4.0...v0.5.0) - 2026-12-21

### Added

- *(doctor)* choose the crash key and show it in status ([#30](https://github.com/265866/blackbox/pull/30))
- *(doctor)* check room for a whole dump and set a dedicated dump file ([#28](https://github.com/265866/blackbox/pull/28))

## [0.4.0](https://github.com/265866/blackbox/compare/v0.3.0...v0.4.0) - 2026-12-13

### Added

- add a live terminal dashboard, tray icon and verified updates ([#26](https://github.com/265866/blackbox/pull/26))

## [0.3.0](https://github.com/265866/blackbox/compare/v0.2.0...v0.3.0) - 2026-12-12

### Added

- *(installer)* [Windows setup](https://github.com/265866/blackbox/pull/24) installs
  `blackbox.exe` in `%ProgramFiles%\blackbox\bin` and adds that folder to the system PATH.
  Leave **Install and start the background recorder** checked to record at startup, or clear it
  for the CLI alone. Open a new terminal and run `blackbox --version` to check the installation.
  Uninstalling from Windows Settings keeps your recordings. The portable ZIP remains available.

## [0.2.0](https://github.com/265866/blackbox/compare/v0.1.0...v0.2.0) - 2026-12-11

### Added

- *(sensors)* record motherboard voltages, VRM temperatures and fan speeds ([#22](https://github.com/265866/blackbox/pull/22))
- *(cli)* show sensor trends and fit reports to the terminal ([#21](https://github.com/265866/blackbox/pull/21))

## [0.1.0](https://github.com/265866/blackbox/releases/tag/v0.1.0) - 2026-12-11

### Added

- *(pawnio)* [**breaking**] read CPU temperatures, voltages and limit reasons through PawnIO ([#14](https://github.com/265866/blackbox/pull/14))
  Before you switch from an earlier development build, update every copy of `blackbox.exe` you
  use to read recordings. Older versions cannot read the new volts unit in recordings with
  per-core VID channels. Use this version or later for `status`, `tail`, and incident samples.
- check crash-dump readiness, archive crash dumps and analyze them ([#10](https://github.com/265866/blackbox/pull/10))
- *(gpu)* record AMD GPUs through ADL and Intel GPUs through IGCL ([#8](https://github.com/265866/blackbox/pull/8))
- *(incidents)* classify how sessions ended and group failures into incidents ([#6](https://github.com/265866/blackbox/pull/6))
- *(decode)* decode crash and hardware-error events into searchable fingerprints ([#5](https://github.com/265866/blackbox/pull/5))
- record driverless hardware sensors to a crash-safe ring ([#4](https://github.com/265866/blackbox/pull/4))

### Fixed

- *(setup)* keep a reinstall that follows uninstall, and name the Windows error ([#19](https://github.com/265866/blackbox/pull/19))
- *(archive)* say an elevated recorder retries a file it couldn't read ([#18](https://github.com/265866/blackbox/pull/18))
- *(incidents)* don't read a silence into Windows' last-alive stamp ([#17](https://github.com/265866/blackbox/pull/17))
- *(incidents)* keep the recorder's last sign of life when a boot is classified again ([#16](https://github.com/265866/blackbox/pull/16))
- *(incidents)* wait out another writer instead of failing with database is locked ([#15](https://github.com/265866/blackbox/pull/15))
- *(capture)* read an empty subscription again without an error ([#11](https://github.com/265866/blackbox/pull/11))
- *(incidents)* match snapshots to sessions by Windows' boot event ([#7](https://github.com/265866/blackbox/pull/7))

### Other

- generate from trellis
