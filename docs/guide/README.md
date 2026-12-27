# Haysher Guide

Haysher Mining Pool Engine is open-source software for running Bitcoin mining pools. With one binary
and your own Bitcoin Core node, you can run any number of solo, pooled, and hybrid pools side by side.
Haysher supports Bitcoin mainnet and regtest.

For each pool, you choose the Stratum ports, enable V1, V2, or both, and set the fees and reward split.
You can also let miners choose how much of a block reward they receive directly when they find a block.

Haysher tracks shares and balances and can send batched on-chain payouts once you configure a payout
wallet and enable `[payouts]`. Miners can monitor their devices live in the built-in web portal.
You can customize the portal or build your own dashboard with the JSON API.

## Pages

1. [Quick Start](quick-start.md) — Start a solo pool on mainnet and connect your first miner.
2. [Installation](installation.md) — Set up Bitcoin Core, build Haysher, and run it as a service.
3. [Configuration](configuration.md) — Look up TOML settings, defaults, and examples.
4. [Pools and Modes](pools-and-modes.md) — Compare reward splits, fees, share accounting, and payouts.
5. [Connect a Miner](mining.md) — Connect to a pool, set worker options, and monitor your fleet.
6. [Groups and Regions](groups-and-regions.md) — Combine instances in several regions into one public view.
7. [Web Portal](frontend.md) — Customize the built-in portal or host it separately.
8. [API Reference](api.md) — Read pool data and subscribe to live updates under `/api/v1`.
9. [Operations](operations.md) — Deploy updates, monitor pool health, and manage backups and payouts.
10. [Development](development.md) — Run a pool on regtest and test your changes.
11. [Contributing](contributing.md) — Report a bug or vulnerability and propose changes.
12. [Architecture](architecture/README.md) — Follow work from a block template to a miner's payout.

Haysher is [MIT licensed](../../LICENSE).
