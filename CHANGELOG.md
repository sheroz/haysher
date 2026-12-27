# HAYSHER

## Unreleased

## [0.4.0] 2026-12-27

* fix: an e2e log test no longer fails at random when a new block arrives.
* docs: guide and readme updated
* **breaking:** `[[secondary_nodes]]` and `[[group.members]]` take `id` in place of `name`.
* **breaking:** `[group]` no longer takes `name`, and `GET /api/v1/group` no longer gives it.
* feat: safer, clearer logging, with optional daily files through the new `[log]` config section.
* test: `tests/e2e/run.sh` keeps each run's log and records its verdict, failed tests, and performance figures.
* fix: distinguish best-share readings from links and keep fleet and worker links visibly underlined.
* feat: show recorded block find times. Historical times display in UTC with local equivalents,
  and charts label their local time zone.

## [0.3.5] 2026-12-21

* fix: keep the fleet actions open long enough for taps on Show full address and Copy address to work.
* fix: show the current fleet once, move address and removal actions into a disclosure,
  and align heading sizes and the Home lookup across the portal.
* fix: align the worker card's footer with its four readings on desktop, with uptime beside
  the last accepted share.
* fix: show the worker's miner and protocol alongside its name and use the pool name on its
  readings card. Personal pools show block-finding odds separately from the worker's finder terms.
* fix: chart refused shares as bars on their own row and show exact counts by interval.
* fix: group names with status on the fleet and worker cards. The worker card shows uptime or last
  seen with its share readings, in two columns on phones.

## [0.3.4] 2026-12-20

* fix: the blocks page shows its note on the table's columns only when there are blocks.
* fix: on phones, the pool card's Last accepted sits below the divider, in one row with Accepted and Refused.
* feat: the portal shows a device's 10-minute hashrate from its 10th share, marked "measuring" before then and
  "filling" until the window has filled. It no longer shows the 1-minute and 1-hour hashrates.
* feat: a worker's assigned difficulty moves from the portal's readings and Workers table to its page's
  "Connection and refusals".
* fix: the portal writes every share difficulty in SI steps, as it writes best shares: 1.70 k, 216.40 M.

## [0.3.3] 2026-12-19

* feat: portal logo and favicon redesigned.
* fix: every portal page has the fleet and worker pages' width and header, so the header no longer moves
  between pages on desktop. The header logo is 24 px.
* feat: compare workers on desktop and mobile, inspect chart readings and refusals, and expand
  connection details and block odds. Switch saved fleets and undo removal in this browser.
* feat: fleet and worker snapshots and streams distinguish assigned difficulty, the latest accepted
  difficulty, the best share in 24 hours and the best recorded share.

## [0.3.2] 2026-12-12

* fix: deploy.sh rolls back when the service fails to restart, not only when it is not ready.
* fix: on group rows, the stats page reads "address hidden" for a row without an address.
* fix: the worker page says a name matching another pool's tag is not written.
* docs: a found block goes to every node not quarantined.
* feat: `GET /api/v1/pool` gives `public_addresses`, and the stats page reads "address hidden" where it is off.
* fix: a known API path called with the wrong method answers a JSON 405, `method_not_allowed`.
* docs: the guide is checked against the code: the odds window, vardiff, caching, units, CORS, and `solo_prefix`.
* fix: the portal's footer says "mainnet", and a duration drops a zero last unit, such as "1 min".
* fix: a newer database's error says to restore a snapshot or run the newer binary, never to delete it.
* fix: deploy.sh's rollback copies and renames, so the running binary cannot block it.
* docs: the security page says what the log records, the peer and payout addresses, and every table holding addresses.
* fix: the outage notice says the pool gets no work from its node, not that it cannot reach it.
* feat: the overview's lookup shows before the pool answers, and a site's `partials/connect.html` follows it.
* fix: the overview keeps the username lookup first once a fleet is saved.
* feat: the overview's setup, miner settings, and authority key cards are partials a site may replace.
* feat: `[admission] max_hash_rate` holds Stratum V2 connections too, over all their channels.
* test: the e2e worker-name test mines each block on a job built on the current tip.
* chore: updated dependencies, rusqlite to 0.44.
* feat: the portal marks the 1-minute hashrate "filling" until its minute has filled.
* feat: the fleet page has the username lookup, to add a fleet.
* feat: each pool's setup gives its Stratum host and ports apart, in the API and on the overview.
* fix: fleet and worker reads no longer go through a device's whole rollup history on every refresh.
* feat: the portal shows the 1 min, 10 min, and 1 h hashrates; 10 min and 1 h read "–" until filled.
* fix: after a restart, the 10-minute hashrate reads from the rollups until telemetry's has refilled.
* feat: the 1-minute hashrate rises from 0 over a device's first minute, and the portal eases its figure.
* feat: the odds take the longest complete window of 1 h, 10 min, and 1 min; none in the first minute.
* feat: the hash-rate chart has a 30-day range and starts at the first data.
* fix: a chart's last bucket, still filling, reads at its rate rather than low.
* feat: the worker page links back to its fleet where this browser saved that fleet.

## [0.3.1] 2026-12-10

* fix: hashrate windows and finder hashrates count from the device's current run, not over its time away.
* feat: each hashrate window carries `span_secs`; the portal shows a filling window's figure with its span.
* feat: the portal's new logo and favicon, the logo drawn in the accent colour.
* fix: block and best-share hashrates leave out the finding share, and show "–" below 10 shares.
* feat: each hashrate window carries `shares`; the portal shows "–" for a window below 10 shares.
* chore: a migration refills stored block hashrates; the previous binary refuses a migrated database.

## [0.3.0] 2026-12-07

* fix: the fleet page's blocks table names each finder by its short address and worker name.
* fix: the worker page's blocks table drops the Finder column, which repeated its own handle.
* feat: block tables name an open fleet's finder by its short address where `public_addresses` allows.
* feat: block tables and the block page give the finder's hashrate and the hash and network difficulty at the
  find.
* feat: schema changes ship as numbered migrations the pool applies at startup, not SQL to apply by hand. Take
  a snapshot before upgrading: the previous binary refuses a migrated database.
* fix: block tables stay in the page's column, show the hash after the height and the status and pool last,
  and leave out the pool and allocated amounts where no block has them.
* fix: "see Blocks" on the fleet and worker pages scrolls to the blocks instead of opening an empty page.

## [0.2.7] 2026-12-05

* fix: a device's odds and waits take its 24-hour hashrate only once a day has filled, until then the longest
  filled window or the 10-minute estimate, so a device back after a gap no longer reads its waits several
  times too long.
* feat: the worker resource's `last_refused` and the worker page give the last refused share's reason.
* fix: the block page names the time zone of when a block was found, beside the header's UTC time.
* fix: the overview shows the Stratum V2 authority key card only where a pool serves V2.
* fix: Stratum connections use TCP keepalive, so a miner that vanished without closing stops holding its
  admission slot about 90 s after its last traffic.
* feat: `partials/block-missing.html`, a portal hook on a block page whose hash the pool does not know.
* feat: `[retention] fleet_days`, on regtest pools that pay only finders, removes a fleet's records and blocks
  that long after its last share.
* feat: a block's own page and `GET /api/v1/blocks/{hash}`: the node's answer, confirmations, header, and
  coinbase outputs by role.
* feat: `haysher_connections_refused_total` and `haysher_connections_sent_away_total` count the connections
  `[admission]` turns away.
* feat: `[admission]` limits Stratum connections per address and in all, and sends away a V1 connection over a
  hashrate ceiling.
* feat: on a test chain, `fixed-d=N` in a V1 password holds the share difficulty for the session.
* feat: `[test_chain] mainnet_addresses` takes mainnet addresses in usernames and lookups on a test chain.
* feat: `[portal] public_addresses = false` keeps every address, shortened ones included, off the stats.
* feat: `[test_chain]` serves a fixed-target regtest chain: templates must carry its bits, the share
  difficulty is capped at its difficulty, and the pool resource gives its bits, subsidy, and block 1.
* fix: a share that is a block is submitted even when it misses the share target.

## [0.2.6] 2026-12-04

* fix: the overview's setup card gives its Stratum URLs before its payout rule and fees, and the V2 authority
  key card its key before the note on key changes.
* feat: with two or more fleets saved, the fleet page alone shows "My fleets", each one's workers online,
  hashrate, and best share, read every 30 s; the tabs start with All fleets.
* fix: the fleet page's tabs keep the order the fleets were saved in; opening one no longer moves it.
* feat: the pool resource gives the share difficulty's floor and ceiling, `share_difficulty`; the overview's miner
  settings explain and give them.
* fix: a Copy button stays beside its value when the value wraps, as a V2 URL does.
* fix: the overview's setup, miner settings, and V2 authority key cards show their text first and their values
  below.
* fix: the portal's headings are in sentence case: "Look up", "Solo setup", "Your balance", "Best shares".

## [0.2.5] 2026-12-03

* feat: the Round card moves from the overview to the stats page, with the group's totals above the Regions card.
* fix: the header links the stats page as Statistics, its title.
* fix: the overview's failed read says the pool's details are unavailable, not live figures.
* feat: a page's HTML holds the words of a failed read, an outage, or a payout status only while it applies,
  in `<template>`s that `data-when` and `data-state` copy in.
* feat: the health notice says the pool's status is unknown after two health checks in a row go unanswered.
* feat: the overview's intro holds its `h1`, the pool's name by default, and comes first; a failed read says
  live figures are unavailable rather than that the pool cannot be reached.
* fix: the header links Balance only where the pool has payout terms, and the balance page is kept out of
  search.
* feat: each best-share row carries the hashrate of the worker that reached it, `null` while its 10-minute
  window was filling; the stats page shows it in a Hashrate column.
* feat: the stats page's two best-share cards become one Best Shares card with "This round" and "Last 24
  hours" tabs; the fleet page's ranks link to their lists.
* feat: a browser keeps every fleet a lookup opens, with a tab for each; a fleet opened from a link replaces
  none, and Forget removes only the fleet shown.
* fix: the fleet page's Workers card fits the page's column, and shows its Window column only when a device has
  a window.
* fix: the fleet and worker pages' pool cards drop the chain height and the blocks count, and show "N blocks
  found" only once there is one.
* fix: "% of network" reads "> 100%" past 100%, as every regtest share is.

## [0.2.4] 2026-12-02

* fix: the overview's Round card shows the height being mined ("Mining block"), not the chain tip.
* fix: V1 refuses a submit for an unknown job as "Job not found", not "Stale job".

## [0.2.3] 2026-12-01

* fix: web portal design improvements: the header's title is white (black on light), "Main" is "Home", and
  Stats follows Blocks; the Round card lists blocks found last.
* fix: the overview's Round card drops its "More stats" link.
* feat: the regions table moves from the overview to the stats page's new Regions card, with each region's
  round start; the group resource gives each member's `round`.
* feat: the stats page is titled Statistics.

## [0.2.2] 2026-11-30

* fix: the blocks page links this instance's finders to their worker pages.
* fix: every node call opens its own connection: reused ones stalled on a slow link to a distant node.
* fix: the overview's "More stats" link sits on the right, apart from the region links.
* fix: the group's best share now matches the member's exactly.
* feat: web portal design improvements; in a group, the blocks page lists every instance's blocks and the
  stats page every instance's stats. The overview's Round card replaces its Statistics and group cards.

## [0.2.1] 2026-11-16

The public release. What it ships, by area:

* **Pools:** any number of solo, pooled, and hybrid pools side by side from one binary and your own Bitcoin
  Core node, each on its own Stratum ports, with its own finder part, fees, PPLNS window, and personal parts
  a worker may ask for; worker names in blocks on request. See [Pools and Modes](docs/guide/pools-and-modes.md).
* **Stratum:** V1 with version rolling and per-connection vardiff; V2 over the Noise handshake, on standard
  and extended channels, with an authority key that can be rotated on an announced day. Usernames carry the
  payout address, the worker name, and an optional fleet password. See [Mining](docs/guide/mining.md).
* **Nodes:** a fleet of Bitcoin Core nodes over RPC and ZMQ: work from the fittest node on the most-work
  chain, failover when one stalls, falls behind, or leaves the chain, and each block submitted to every node
  and kept on disk until one answers.
* **Accounting:** a durable share journal, difficulty-weighted PPLNS, an append-only ledger with coinbase
  maturity, and batched on-chain payouts from a wallet on the node, encrypted if you choose, with a fee
  reserve, reconciliation at startup, and a pause when a paid block leaves the chain.
* **Storage:** one SQLite database, with snapshots on a timer and after each allocation and payout.
* **Portal and API:** the web portal, embedded in the binary and branded by config, over the JSON API under
  `/api/v1`, with live streams: fleets and workers by opaque handles, never by address; private fleets;
  private balances; pool stats; and groups of instances. Any static host can serve the same app as a site of
  your own. See [The Web Portal](docs/guide/frontend.md) and the [API Reference](docs/guide/api.md).
* **Operations:** a health check, Prometheus metrics, `deploy.sh` with rollback, `unlock.sh` and
  `payout-wallet.sh` for an encrypted payout wallet, and templates for the systemd unit, backups, a tunnel,
  and monitoring. See [Operations](docs/guide/operations.md).
* **Documentation:** [the guide](docs/guide/README.md), for operators and miners, with pages on development,
  contributing, and the architecture.
