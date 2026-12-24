# Run token usage and costs

Baton does not look up model prices, and the Pi runtime does not currently report token usage. Usage and cost are therefore shown as unavailable for Pi steps, not as zero.

Usage can still appear on a step attempt when it is supplied with an explicit `submit` result, and older runs may contain usage and price snapshots recorded by the removed Rig runtime. Unreported counters remain unknown.

Run list/detail API responses and the CLI `run progress` projection expose a computed `usageSummary`, which the Web run page uses when present. The CLI also includes the latest attempt's `usage` and a `usageObservations` entry for every persisted attempt (with `usage: null` when unavailable). Totals require complete observations with matching currency and price unit; consumers must treat missing observations as unavailable. Recorded costs are estimates, not invoices.
