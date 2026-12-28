# Memory

- 2026-12-07: - 2026-12-07: the harness logs session events as `event: <kind> {json}` lines in `state/fx-agents/logs/<program>/*.log` (debug level), not YAML; the testkit's `log_events` reads them and the test env sets `[harness] log-level = "debug"`. Open nits: anchor the `event:` regex, sort log files by name. Main at 78205e9; no src change since v1.22.0, so no release was cut.
