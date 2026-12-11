# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0](https://github.com/265866/blackbox/releases/tag/v0.1.0) - 2026-12-11

### Added

- *(pawnio)* [**breaking**] read CPU temperatures, voltages and limit reasons through PawnIO ([#14](https://github.com/265866/blackbox/pull/14))
- check crash-dump readiness, archive crash dumps and analyze them ([#10](https://github.com/265866/blackbox/pull/10))
- *(incidents)* classify how sessions ended and group failures into incidents ([#6](https://github.com/265866/blackbox/pull/6))
- *(decode)* decode crash and hardware-error events into searchable fingerprints ([#5](https://github.com/265866/blackbox/pull/5))
- record driverless hardware sensors to a crash-safe ring ([#4](https://github.com/265866/blackbox/pull/4))

### Fixed

- *(setup)* keep a reinstall that follows uninstall, and name the Windows error ([#19](https://github.com/265866/blackbox/pull/19))
- *(archive)* say an elevated recorder retries a file it couldn't read ([#18](https://github.com/265866/blackbox/pull/18))

### Other

- generate from trellis
