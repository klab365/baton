# Run token usage and costs

Baton reads token usage and cost from the managed Pi session after each agent turn, including turns spent correcting a rejected report. Input tokens include cached input; cache reads and writes are also shown separately.

Costs are Pi's estimates based on its model catalog, not invoices. With a subscription, they show what the same calls would cost at list prices. If Pi knows no price for a model, or a turn failed, the cost total is unavailable rather than zero or incomplete. Shell and human steps use no model and do not affect the total.

Older runs may contain usage and price snapshots recorded by the removed Rig runtime. Unreported counters remain unknown.

Run list/detail API responses and the CLI `run progress` projection expose a computed `usageSummary`, which the Web run page uses when present. The CLI also includes the latest attempt's `usage` and a `usageObservations` entry for every persisted attempt (with `usage: null` when unavailable). Totals require complete observations for every agent attempt with matching currency and price unit; consumers must treat missing observations as unavailable.
