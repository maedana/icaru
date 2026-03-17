# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] - 2026-03-18

### Fixed

- Handle RECURRENCE-ID so moved recurring event instances no longer appear at their original date
- Handle EXDATE so deleted recurring event instances are excluded from RRULE expansion

## [0.1.0] - 2026-02-23

### Added

- Initial release of icaru iCal calendar viewer/syncer CLI
- View today's, this week's, this month's, or upcoming N days' events
- `pull` subcommand to sync calendars from remote iCal URLs
- Recurring event support via RRULE expansion
- Local system timezone display for event times
- Color-coded calendar output using terminal colors
- Configurable data directory via `--dir` flag
- MIT license
