# HAYSHER

## Unreleased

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
