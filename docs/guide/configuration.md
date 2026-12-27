# Configuration

One TOML file configures all pools in a Haysher instance. Choose Bitcoin mainnet or regtest with
`network`, then add a [`[[pools]]`](#pools) entry for each pool. Each entry sets its own Stratum
listeners and reward split and can override the global fees and accounting window.

Run `haysher serve --config <file>` to start the instance. Haysher checks the file before opening any
ports. Unknown keys and invalid values stop startup with an error such as
`invalid config pool.toml: vardiff.floor: must be a positive number`. Restart Haysher to apply changes.

See [config/mainnet.toml](../../config/mainnet.toml) and [config/regtest.toml](../../config/regtest.toml)
for annotated examples and [src/config.rs](../../src/config.rs) for the validation rules.

## A Short Example

This mainnet example runs solo and hybrid pools with a shared 1% fee. Replace both placeholder
addresses before use. The hybrid pool records balances but leaves payouts disabled. To enable them,
see the [mainnet payout example](pools-and-modes.md#balances-and-payouts).

```toml
network = "main"                     # "main" or "regtest"
data_dir = "/opt/haysher/data"   # the database, the keys, and found blocks

[node]                               # the primary node, on this host
rpc_url = "http://127.0.0.1:8332"
cookie_file = "/var/lib/bitcoind/.cookie"
zmq_hashblock = "tcp://127.0.0.1:28332"
rpc_timeout_secs = 10.0
longpoll_timeout_secs = 120.0

[[pools]]                            # solo: the finder takes the whole miner portion
id = "solo"
name = "Solo"
v1 = "0.0.0.0:3333"
v2 = "0.0.0.0:3334"
finder = { percent = 100 }

[[pools]]                            # hybrid: a third to the finder, the rest shared by work
id = "hybrid"
name = "Hybrid"
v1 = "0.0.0.0:5333"
v2 = "0.0.0.0:5334"
finder = { percent = 33.33 }

[[fees]]                             # paid by every block of every pool without fees of its own
name = "operator"
address = "bc1q…"
percent = 1.0

[addresses]
pool_wallet = "bc1q…"                # takes what finders leave; required even with solo pools only

[accounting]                         # the PPLNS window of pools that share
window_min_work = 0.0

[public]
host = "pool.example.com"            # what the portal tells miners to connect to

[stratum]
authorize_timeout_secs = 60.0

[vardiff]
floor = 1.0
ceiling = 1_000_000.0
share_interval_secs = 10.0

[telemetry]
rollup_secs = 60

[portal]
bind = "0.0.0.0:8080"
lookups_per_minute = 30

[metrics]
bind = "127.0.0.1:9100"              # keep on loopback
```

## Required and Optional Sections

A config must have `network`, `[node]`, at least one `[[pools]]` entry, `[stratum]`, `[metrics]`,
`[portal]`, `[vardiff]`, `[telemetry]`, `[addresses]`, and `[accounting]`. Every other section is
optional: `[[secondary_nodes]]`, `[public]`, `[api]`, `[coinbase]`, `[[fees]]`, `[payouts]`, `[group]`,
`[geo]`, `[stats]`, `[backup]`, `[log]`, `[test_chain]`, `[admission]`, and `[retention]`.

Durations are in seconds and take any positive number, such as `10` or `0.5`; zero is refused. Where the
tables below say "integer", a fraction is refused.

## Top-Level Keys

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `network` | `"main"` or `"regtest"` | required | The chain the pool mines. Every address in the config must be on it, and every node must report it. |
| `data_dir` | path | `data/<network>`, such as `data/main` | Holds the database, `sv2-authority.key`, `handle.key`, and `blocks/`. Created on first run. |

A relative `data_dir`, like every relative path in the config, is read against the pool's working
directory. Testnet and signet are not supported.

## `[node]`

The primary node: the one on the pool's own host, and the one that holds the payout wallet where payouts
are configured.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `rpc_url` | string | required | The node's RPC URL, such as `http://127.0.0.1:8332`. |
| `cookie_file` | path | none | The node's `.cookie` file. |
| `rpc_user` | string | none | An RPC user, with `rpc_password` or `rpc_password_file`. |
| `rpc_password` | string | none | That user's password, in the config. |
| `rpc_password_file` | path | none | A file holding that user's password. |
| `zmq_hashblock` | string | required | The node's ZMQ `hashblock` endpoint, such as `tcp://127.0.0.1:28332`. |
| `rpc_timeout_secs` | seconds | required | The timeout of every RPC call but the long poll. |
| `longpoll_timeout_secs` | seconds | required | The timeout of the long-polled `getblocktemplate`. |
| `stuck_secs` | seconds | 30 | How long a healthy node's tip may have less chain work than the fleet's best before it counts as stuck. |
| `recovery_secs` | seconds | 60 | How long a node out of a fault must pass its checks before it sources templates again. |

Credentials take one of three forms: `cookie_file` alone, `rpc_user` with `rpc_password`, or `rpc_user`
with `rpc_password_file`. Any other combination is refused. A password file must hold a password and be
readable by its owner alone (`chmod 600`), or the pool refuses to start. The cookie file is not checked at
startup: it is read on every call, because the node writes a new one each time it starts.

`stuck_secs` and `recovery_secs` apply to every node of the fleet, primary and secondary alike.

## `[[secondary_nodes]]`

The other nodes of the fleet, in order, each an entry of its own. Without any, the primary is the whole
fleet. With them, a block template comes from a fit node, and a found block goes at once to every node not
quarantined.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `id` | string | required | The node's id in logs and metric labels: 1 to 32 lower-case letters, digits, and `-`. |
| `rpc_url` | string | required | As in `[node]`. |
| `cookie_file` | path | none | As in `[node]`. |
| `rpc_user` | string | none | As in `[node]`. |
| `rpc_password` | string | none | As in `[node]`. |
| `rpc_password_file` | path | none | As in `[node]`. |
| `zmq_hashblock` | string | required | As in `[node]`. |
| `rpc_timeout_secs` | seconds | `[node]`'s | As in `[node]`. |
| `longpoll_timeout_secs` | seconds | `[node]`'s | As in `[node]`. |

Each `id` must be unique and never `primary`, which is `[node]`'s. Credentials take the same three forms
as `[node]`'s. [Installation](installation.md) says how to reach a node on another host safely.

## `[[pools]]`

One entry per pool, in the order the portal lists them. At least one is required. [Pools and
modes](pools-and-modes.md) explains how the finder part, fees, and PPLNS window fit together.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `id` | string | required | 1 to 32 lower-case letters, digits, and `-`; never `fleet`. Keys the pool's blocks, balances, window, and worker handles. |
| `name` | string | the `id` | What the portal calls the pool: 1 to 64 characters. |
| `v1` | address and port | none | The Stratum V1 listener, such as `0.0.0.0:3333`. |
| `v2` | address and port | none | The Stratum V2 listener, such as `0.0.0.0:3334`. |
| `public_v1` | port | `v1`'s port | The V1 port miners reach, when a proxy or port forward differs from the listener. |
| `public_v2` | port | `v2`'s port | The V2 port miners reach, likewise. |
| `finder` | portion | required | The direct payment to the miner who finds a block, capped at the reward left after fees. |
| `personal` | table | none | The range of direct payments each worker can choose from. |
| `fees` | list of fee tables | the global `[[fees]]` | The pool's own fee outputs, in place of the global ones; `fees = []` for none. |
| `accounting` | table | the global `[accounting]` | The pool's own PPLNS window. |
| `coinbase` | table | the global `[coinbase]` | The pool's own worker-name settings. |

The pool refuses:

* an `id` used twice, or one that is not 1 to 32 of `a`–`z`, `0`–`9`, and `-`, or is `fleet`;
* a pool with neither `v1` nor `v2`;
* a listener on a port another listener takes: the same port on the same address, or on any address
  when either listens on every one (`0.0.0.0` or `[::]`);
* `public_v1` without `v1`, `public_v2` without `v2`, or a public port of 0.

Changing a pool's `id` starts a new pool; the old id's blocks and balances stay in the database and still
show.

### Portions

`finder`, the bounds of `personal`, and each fee take a portion: exactly one of

* `percent`: a percentage of the block's whole reward, from 0 to 100, to at most four decimal places;
* `btc`: a fixed amount in BTC, to at most eight decimal places;
* `sats`: a fixed amount in whole satoshis.

A fixed amount is at most 21 million BTC, and does not halve with the subsidy. Written inline, a portion
reads `finder = { percent = 100 }`, `finder = { btc = 0.5 }`, or `finder = { sats = 50_000_000 }`.

### `finder`

The `finder` setting determines the [mining mode](pools-and-modes.md#solo-pooled-and-hybrid).

* **Solo** — Set `percent = 100` to pay the finder the entire reward after fees.
* **Pooled** — Set `percent = 0` or a fixed amount of zero to share the reward after fees by work.
* **Hybrid** — Set a percentage between 0 and 100 or a positive fixed amount to pay the finder
  directly and share the remainder by work.

A `finder` of 0 is allowed. A percent below 100 must leave the pool output something beside the pool's
fees: the finder's percent and the fees' percents together must stay below 100%. A fixed amount above 0
must be at least 330 sats, the P2TR dust limit, so it is never dust whatever address the finder mines to.

### `personal`

`personal = { min = { percent = 10 }, max = { percent = 90 } }` lets each worker choose a finder
part from 10% to 90%. A worker using `<address>.<worker>+50` requests 50%. A worker that omits the
option uses the pool's `finder` setting. See [The Username](mining.md#the-username).

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `min` | portion | 0% | The lowest finder part a worker may choose. |
| `max` | portion | 100% | The highest. |

Each bound may be 0; a fixed bound above 0 must be at least 330 sats. With both bounds in one form,
`min` must not be above `max`, and a `finder` in that form must lie between them. Bounds in different
forms are compared on each job, where `max` wins.

### `[[pools.fees]]`

A pool's own fee outputs, each a table as `[[fees]]` takes it, and checked the same way. Written as
`[[pools.fees]]` entries under the pool, or `fees = []` for a pool that pays none while global fees exist.

### `[pools.accounting]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `window_multiplier` | number | `[accounting]`'s | As in `[accounting]`. |
| `window_min_work` | number | `[accounting]`'s | As in `[accounting]`. |

`maturity_buffer` is global and refused here.

### `[pools.coinbase]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `worker_names` | boolean | `[coinbase]`'s | As in `[coinbase]`. |
| `worker_names_opt_in` | boolean | `[coinbase]`'s | As in `[coinbase]`. |

The coinbase `tag` stays global. A pool that ends up with both `worker_names` and `worker_names_opt_in`
on, from its own table or from `[coinbase]`, is refused.

## `[[fees]]`

The fee outputs every coinbase carries after the miner portion, in this order, for every pool that sets
no `fees` of its own. Without any, the miner portion is the whole reward.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `name` | string | required | What the portal calls the receiver, such as `operator`: 1 to 64 characters, each name once. |
| `address` | Bitcoin address | required | Where the output pays, on the configured network. |
| `percent` | number | none | A percent of the block's whole reward, rounded down to the satoshi. |
| `btc` | number | none | A fixed amount in BTC. |
| `sats` | integer | none | A fixed amount in satoshis. |

Each fee takes exactly one of `percent`, `btc`, and `sats`, and it must be above 0. A fixed amount must be
at least its address's dust limit. The percents of one list together must stay below 100%, so the miner
always has something. Each fee is capped at what the fees before it leave. Each output adds about 31
bytes to the coinbase, so keep the list short.

## `[accounting]`

The PPLNS window of every pool that shares its blocks: a block's pool output is shared among the last
max(`window_multiplier` × network difficulty, `window_min_work`) of accepted work, in difficulty-1 units.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `window_multiplier` | number | 2.0 | k: the window as a multiple of the network difficulty. Must be positive. |
| `window_min_work` | number | required | W_min: the window's floor, in difficulty-1 units. Zero or positive. |
| `maturity_buffer` | integer | 0 | Blocks beyond coinbase maturity (100) before a block's allocations become available balances. |

A change applies to jobs issued after the restart that makes it. On regtest, whose network difficulty is
a fraction of one share, `window_min_work` sets the window.

## `[addresses]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `pool_wallet` | Bitcoin address | required | Receives the part of each block reward shared among miners. |

It is required even when every pool is solo, and must be on the configured network.

## `[payouts]`

This section enables automated, batched on-chain payouts across all pools in the instance. Without
it, Haysher records shared balances but sends no payouts. Direct payments to block finders are
independent of this setting.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `wallet` | string | required | The payout wallet's name on the primary node: 1 to 64 letters, digits, `-`, and `_`. |
| `threshold_sats` | integer | required | The minimum payout, which an address's available balances in every pool together must reach. At least 330. |
| `interval_secs` | seconds | required | How often a batch is attempted. |
| `outputs_per_batch` | integer | required | The most addresses one batch pays: 1 to 1,000. |
| `fee_rate` | number | regtest: required | The fee rate a batch pays on regtest, in sat/vB, or the node's minimum if that is higher. Positive, at most `fee_rate_cap`. Refused on mainnet. |
| `confirmation_target` | integer | mainnet: required | The blocks within which a mainnet batch should confirm: it pays the node's `estimatesmartfee` for them, or the node's minimum if that is higher, and is deferred while the node has no estimate. 1 to 1,008. Refused on regtest, which has no estimates. |
| `fee_rate_cap` | number | required | A rate above it defers the batch. Positive. |

The operator's fee reserve covers the transaction fee for each batch. See
[The Payout Wallet](operations.md#the-payout-wallet) for wallet setup and funding the reserve.

The payout wallet may be encrypted, so that nothing on the host can spend from it while it is locked. A batch
is then funded and reserved as usual, its inputs locked, and waits to be signed until the wallet is unlocked
with `walletpassphrase`; the next interval after that signs and sends it. While it waits, the health check's
`payouts` reads `locked`, and `haysher_payouts_locked` is 1. The wait is logged once, and survives a
restart.

## `[public]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `host` | string | the request's `Host` | Where miners connect, as the portal's connection settings give it. |
| `domains` | list of strings | `[]` | The sites' domains, for an instance that several sites share. |
| `solo_prefix` | boolean | false | Give solo pools `solo.<domain>` in place of `stratum.<domain>`. |
| `authority_switch` | string | none | The day, `YYYY-MM-DD`, a new Stratum V2 authority key takes over, announced on the overview. |

`host` is a domain name or an IP address, an IPv6 one in brackets, with no scheme and no port; each pool's
ports come from its `public_v1` and `public_v2`. Without it, the portal names the host the browser used.

`domains` serves a portal behind a web proxy, such as Cloudflare's, that does not pass Stratum: each site
gets a DNS-only `stratum.` name for miners. A request to one of the domains, or to a name under it, is told
to connect to `stratum.` before that domain, so with `domains = ["example.com"]`, both `example.com` and
`portal.example.com` name `stratum.example.com`. A request to any other host, such as an IP address, names
that host. `domains` takes domain names only, and cannot be set beside `host`.

With `solo_prefix`, a solo pool's name is `solo.` before the domain, such as `solo.example.com`; other
pools keep `stratum.`. Give each site a DNS-only `solo.` name too before setting it. It changes nothing
beside `host`, or for a request to any other host.

`authority_switch` announces a rotation of the authority key, together with the next key that
`haysher authority next` makes in the data directory: the overview then shows the next key and the day
under the current one ([operations](operations.md#rotating-the-authority-key)). Either one alone announces
nothing, and the pool logs a warning.

## `[stratum]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `authorize_timeout_secs` | seconds | required | A connection that has not authorized (V1) or opened a channel (V2) by then is closed. |

## `[vardiff]`

The share difficulty each connection is held to, adjusted to aim at one share per interval.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `floor` | number | required | The lowest share difficulty. Positive; may be below 1. |
| `ceiling` | number | required | The highest. At least `floor`. |
| `share_interval_secs` | seconds | required | The time between shares the difficulty aims at. |

[config/mainnet.toml](../../config/mainnet.toml) keeps the floor at 1; a floor below 1 is accepted. The
overview's miner settings give miners the floor and ceiling, from the pool resource's `share_difficulty` ([API](api.md)).

## `[telemetry]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `rollup_secs` | integer | required | The period each stored rollup row of a worker's shares covers, a minute in the examples. Positive. |

## `[portal]`

The portal, [web/](../../web/), and the JSON API, `/api/v1`, on one listener ([the web portal](frontend.md)).

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `bind` | address and port | required | Where the portal listens, plain HTTP, such as `0.0.0.0:8080`. |
| `lookups_per_minute` | integer | required | Username lookups each client address may make a minute. Positive. |
| `streams_per_ip` | integer | 20 | The API's event streams each client address may hold open. Positive. |
| `max_streams` | integer | 2000 | Event streams the pool holds open in all. Positive. |
| `trusted_proxy` | IP address | none | The reverse proxy whose `X-Forwarded-For` names the client. |
| `keep_offline_days` | integer | 7 | Days an offline device stays on its fleet's page. Positive. |
| `site` | path | none | The `site.json` of the portal's brand: its name, description, and optional title and origin. Unset, Haysher's own. |
| `overlay` | path | none | A directory laid over the portal's files, `web/src/`: each file replaces the one of the same path, or is added. |
| `public_addresses` | boolean | true | Whether the stats and the blocks lists show each open fleet by its shortened address, its first 6 and last 4 characters; a blocks list shows it only for a block that paid that address. With `false`, no public page or resource shows an address, whole or shortened; a fleet's own page, which only its link opens, still shows its address. |

Behind a reverse proxy, set `trusted_proxy` to its address, such as `127.0.0.1`. Only a request from that
address has its `X-Forwarded-For` read, so the limits key on each visitor; without it, they key on the
peer's address.

`site` and `overlay` brand the portal as `web/build.py --site` and `--overlay` brand a build of it for a
static host ([its brand](frontend.md#its-brand)), so one site directory serves both. A path is relative to
the pool's working directory. Both are read once, at startup, so a change takes a restart. The pool does
not start when `site` cannot be read or lacks `name` or `description`, when its `origin` is not an
origin, when `overlay` is not a directory, or when a page names a partial or a `{{key}}` the site does not
have; the error names the file. The portal's pages always call the pool's own API, so `site.json`'s `api` is
ignored.

## `[api]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `allowed_origins` | list of strings | none | The origins whose browser pages may call `/api/v1`. |

Without it, the API is same-origin only. Each entry is one exact origin, such as
`https://dashboard.example.com`: `http://` or `https://`, a lower-case host, and an optional port, with no
path, no trailing slash, and no wildcard. Anything else is refused. [API reference](api.md) and
[frontend](frontend.md) say when a site of your own needs it.

## `[metrics]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `bind` | address and port | required | Where the Prometheus endpoint, `/metrics`, listens, such as `127.0.0.1:9100`. |

Keep it on loopback. [Operations](operations.md) lists the series.

## `[coinbase]`

What every coinbase's scriptSig says after the block height.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `tag` | string | `/haysher/` | Shown by block explorers as the pool's name: 1 to 32 printable ASCII characters. |
| `worker_names` | boolean | false | Follow the tag with `Mined by <worker>/` in every block. |
| `worker_names_opt_in` | boolean | false | Do so only for a worker that adds `+name` to its username. |

The worker name is the part of the username after the address's dot, cut to 32 characters. A name that
matches a mining pool's tag, from the list shipped with the release in `src/mining/pool-tags.json`, is left
out of the coinbase; the worker still logs in. A name written to a block stays on the chain for good, so
both are off by default. A pool may set either under its own `[pools.coinbase]`, and no pool may have both
on.

At startup, the pool checks that each pool's longest possible scriptSig, with the block height, the tag,
worker names where they are on, the extranonces, and their push opcodes, fits Bitcoin's 100-byte limit,
and refuses to start when it does not.

## `[group]`

Other Haysher instances, each on its own host. The stats page's Round card adds their figures to this
instance's, as totals only, and the blocks and stats pages list their blocks and stats beside this
instance's. With `show_members`, the stats page's Regions card lists each instance. Without `[group]`, the
portal shows this instance alone. [Groups and Regions](groups-and-regions.md) gives a three-region example.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `refresh_secs` | seconds | 30 | How often each member is read. |
| `label` | string | none | This instance's public label, shown with `show_members`. |
| `show_members` | boolean | false | List each instance on the stats page, its rows on the blocks and stats pages, and in the API by its label. |

At least one `[[group.members]]` entry is required. With `show_members`, `[group]` and every member need a
`label`: 1 to 32 printable characters. A label is checked even without `show_members`.

### `[[group.members]]`

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `id` | string | required | The member's id in logs and metric labels, never shown: 1 to 32 lower-case letters, digits, and `-`. |
| `url` | origin | required | The member's origin, such as `https://pool.example.com`, read at `<url>/api/v1/pool`, `/api/v1/stats`, and `/api/v1/blocks`. Never shown. |
| `label` | string | none | Public text the pages show with `show_members`. |
| `link` | origin | none | The origin of the member's portal, which its label links to, and its finders on the blocks page. |

Each member's `id` and `url` must be unique, and `url` and `link` exact origins, as `[api]` takes them.

## `[geo]`

The IP-to-country database the stats page counts connected workers by country from. Without `[geo]`, the
page has no countries.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `database` | path | required | A MaxMind DB file, such as DB-IP's IP to Country Lite or MaxMind's GeoLite2 Country. |
| `min_workers` | integer | 1 | The fewest connected workers a country is shown with; fewer count as "Elsewhere". At least 1. |

The file must exist when the pool starts, or it refuses to. The pool checks it hourly and reopens it when
it changes, so a monthly update needs no restart. Only a connection's country is kept, never its address.
A `min_workers` above 1 keeps a row from showing one worker's hashrate beside where it is.

## `[stats]`

How many rows each list of the stats page and `GET /api/v1/stats` shows.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `best_shares_round` | integer | 10 | Fleets by best share since the last block. |
| `best_shares_24h` | integer | 10 | Fleets by best share over the last 24 hours. |
| `hash_rates` | integer | 10 | Fleets by hashrate now. |
| `miner_types` | integer | 10 | Miner types; the rest fold into "Other". |
| `countries` | integer | 10 | Countries; the rest fold into "Elsewhere". |

Each is at least 1. A fleet's own ranks count every fleet, whatever the lists show.

## `[backup]`

Snapshots of the database. Without `[backup]`, the pool takes none.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `dir` | path | `backups` | Where snapshots are written, relative to `data_dir`. Created if missing. |
| `interval_secs` | integer | 900 | Seconds between snapshots. Positive. |
| `keep` | integer | 96 | How many of the newest snapshots are kept; older ones are removed. At least 1. |

The pool takes a snapshot when it starts, every `interval_secs`, and at once after a block with a pool
output is allocated or a payout batch is broadcast, so the records that move money wait for no interval.
[Operations](operations.md#snapshots) says how to copy them off the host and restore one.

## `[log]`

Where the running pool logs. Without `[log]`, it logs to standard output, which under systemd is the journal.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `output` | `"stdout"` or `"file"` | `"stdout"` | `"file"` writes a file for each UTC day, such as `haysher-2026-01-31.log`. |
| `dir` | path | `logs` | Where the files go, relative to `data_dir`. Created if missing, for the pool's user alone. |
| `keep` | integer | none | How many of the newest files are kept, the current one included; older ones are removed. At least 1. Without it, every file is kept. |

`dir` and `keep` are refused without `output = "file"`. `RUST_LOG` sets the level for both outputs, and the
other `haysher` commands log to standard error whatever this section says. [Operations](operations.md#logs)
says how to read each and how to choose.

## `[test_chain]`

A fixed-target test chain: a regtest chain whose node holds every block after genesis to one target, so that
finding a block takes real work at a difficulty you choose. Use it to let miners see their hardware find a
block, and the node accept it, in seconds or minutes rather than years. Stock Bitcoin Core has no such
option: the node must be built to enforce the bits, and the pool checks that it does. Accepted only with
`network = "regtest"`.

The node is Bitcoin Core with two regtest-only options from a public fork: `-fixedbits=<bits>`, and
`-fixedsubsidy=<sats>`, which pays one subsidy at every height, with no halving.
[Dockerfile.bitcoind-fixedbits](../../tests/e2e/Dockerfile.bitcoind-fixedbits) builds it. Start it with
`-maxtipage=2000000000` too: a fresh chain's tip is regtest's genesis, from 2011, so without it the node
reports initial block download, the pool gives no work while it does, and no block is ever found.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `bits` | 8 hex digits | required | The compact target every block after genesis carries, such as `"1b068db2"`, difficulty 10,000. Canonical, and no easier than regtest's limit, `207fffff`. |
| `mainnet_addresses` | boolean | false | Whether usernames and lookups take mainnet addresses too. A coinbase pays an address's output script, which is the same on every network, so a tester keeps the username they mine with. Refused beside `[payouts]`, which pays addresses on the node's own chain. |

* A node whose template carries other bits runs other consensus rules, so the pool treats it as on another
  chain: it is quarantined and gives no work until restarted with the right config, and the health check
  reads `wrong_chain`.
* `[vardiff] ceiling` is capped at the chain's difficulty, and a `floor` above it is refused. Firmware working
  to a share target harder than the block target would never send the blocks it finds.
* A V1 miner may hold its share difficulty with `fixed-d=N` in its password, within the vardiff bounds
  ([Mining](mining.md#stratum-v1)). The pool refuses it on any other chain.
* A share that is a block is always submitted, even when it misses the share target, and credited at the
  block's target.
* With `mainnet_addresses`, every address is read in its mainnet form, a regtest one included, so either form
  of one script names one fleet. A fleet page shows the mainnet form.
* `GET /api/v1/pool` gives the chain under `test_chain` ([API](api.md)): its bits, its difficulty, the
  subsidy, and block 1, which tells one chain from another, since every test chain starts from regtest's
  genesis.

At a hashrate of H hashes a second, a block takes `difficulty × 2^32 / H` seconds on average: difficulty
10,000 gives about 43 s at 1 TH/s.

## `[admission]`

The Stratum connections the pool admits. Without `[admission]`, or for a key left out, there is no limit.

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `connections_per_ip` | integer | none | Connections each client address may hold open, over every listener, V1 and V2. At least 1. |
| `max_connections` | integer | none | Connections the pool holds open in all. At least 1. |
| `max_hash_rate` | number | none | The hashrate a connection may show, V1 or V2, in hashes a second, such as `5e12` for 5 TH/s. Positive. |
| `over_message` | string | "This pool is for slower miners: connect to one for your hashrate" | What a connection over `max_hash_rate` is told before it is closed. Not empty. |
| `refusal_secs` | integer | 3600 | How long the address of a connection over `max_hash_rate` is then refused. Positive. |

* A connection over a limit is closed as soon as it is accepted, before anything is read.
* A connection counts until it closes. One whose miner vanished without closing, such as a device that
  restarted, is closed by TCP keepalive about 90 s after its last traffic.
* A connection's hashrate is measured from its accepted shares over the last minute. It is first checked
  once the connection has been open a minute, then at each share. A V2 connection is measured over all its
  channels, so a proxy carrying a farm over one connection is held to `max_hash_rate` as one miner. The
  hashrate a V2 channel reports is not judged. Over `max_hash_rate`, the connection is told `over_message`
  and closed, and its address is refused on every listener for `refusal_secs`. A block it found is never
  lost: the pool submits it before the share is credited.
* A V1 connection is told by `client.show_message`, which firmware such as AxeOS shows. A V2 connection gets a
  CloseChannel for each of its channels, with `over_message`, cut to 255 bytes, as the reason.
* A connection sent away is logged as a warning. One refused when accepted is logged at debug only, since
  firmware retries every minute or so; `haysher_connections_refused_total` counts them by reason
  ([Operations](operations.md)).
* Use them on a test chain whose difficulty suits slower miners ([`[test_chain]`](#test_chain)): one miner
  far faster than the chain would take every block, and above about a block a second it runs the chain's
  clock ahead until the node refuses blocks as too new. Name the right pool for faster miners in
  `over_message`.

## `[retention]`

How long the pool keeps a fleet's records. Without `[retention]` they are kept for good.

```toml
[retention]
fleet_days = 30
```

| Key | Type | Default | What it does |
| --- | --- | --- | --- |
| `fleet_days` | number | required | Days after its workers' last share that a fleet's records are removed. A fraction of a day is taken; it must last at least two `[telemetry] rollup_secs` periods. |

* A fleet, open or private, whose workers have had no share for `fleet_days` is removed in one transaction:
  its fleet rows, its workers' rollups, totals, and best shares, and the blocks they found, with the copies
  of those blocks in `blocks/` under the data directory. It is counted from the fleet's last share, not each
  block's age, so an active fleet's history stays whole. A fleet with a worker connected is kept.
* Lookups and pages then find nothing of it. A worker that returns gets the same handle, and its old links
  work again, with a fresh history.
* A removed block's page and resource say its record has expired while the node still has the block. Its
  coinbase, and the address it pays, stay in the node's chain.
* The rollup task runs the removal at each period's end.
* It is taken only with `network = "regtest"`, and refused beside `[payouts]` or where any pool can pay a
  pool output or a fee: the accounting needs the record of every block whose coinbase the pool wallet holds,
  so removing one would stop payouts.
