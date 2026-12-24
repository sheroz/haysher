# Quick Start

Run a solo pool on Bitcoin mainnet, connect your first miner, and check its hashrate in the built-in
portal. For a systemd service or firewall settings, see [Installation](installation.md).

## What You Need

* A Linux host with a fully synced Bitcoin Core node. The pool waits while the node is in initial block
  download. A pruned node works too, and needs about 25 GB of disk with `prune=10000`.
* Git, a stable Rust toolchain from [rustup](https://rustup.rs), and a C compiler.
* A Bitcoin payout address you control and a miner, such as a Bitaxe.

## Set Up the Node

Haysher requests block templates over RPC and receives new block notifications over ZMQ.
Enable both in `bitcoin.conf`.

```ini
server=1
zmqpubhashblock=tcp://127.0.0.1:28332
```

Restart Bitcoin Core after the change. Haysher can authenticate with the node's cookie file or an
RPC username and password. You can leave `txindex` disabled.

## Build

Clone the repository. The startup script builds `target/release/haysher` after you edit the config.

```sh
git clone https://github.com/sheroz/haysher.git
cd haysher
```

## Configure

Open [config/mainnet.toml](../../config/mainnet.toml). The example defines three pools and charges
no fees. For a solo-only setup, keep the `[[pools]]` entry with `id = "solo"`. Remove the two
`[[pools]]` entries for `pooled` and `hybrid`, stopping just before `[stratum]`.

* Under `[node]`, check `rpc_url` and `zmq_hashblock`. Set `cookie_file` to the path of the node's
  `.cookie` file, or replace it with `rpc_user` and `rpc_password`.
* Under `[addresses]`, **replace the example `pool_wallet` address with one you control**. The example's
  private key is public. Haysher requires this setting even for a solo pool, which pays the miner's
  address directly.
* Under `[public]`, uncomment `host` and set it to the domain name or IP address miners use to
  connect. By default the portal shows the host the browser used. For a web proxy, see
  [public settings](configuration.md#public).

**Before offering pooled or hybrid mining**, set up the [payout wallet](operations.md#the-payout-wallet)
and configure [`[payouts]`](configuration.md#payouts). The mainnet example records shared balances
but leaves automated payouts disabled. [Pools and Modes](pools-and-modes.md) explains how each mode pays.

## Start

```sh
./mainnet.sh
```

[mainnet.sh](../../mainnet.sh) builds the release binary and runs
`haysher serve --config config/mainnet.toml`. It logs to the terminal and to a new file in
`data/main/logs/` on each run. Ctrl-C stops the pool. Set `RUST_LOG` to change the log level; the
default is `info`.

The pool keeps its state in `data/main/`, which it creates on its first run. Keep that directory: it
holds the database, the SV2 authority key, and the key behind every portal link.

The pool has started once every listener is bound, when this reports `haysher_ready 1`:

```sh
curl -s 127.0.0.1:9100/metrics | grep haysher_ready
```

Miners get work once the node is synced, which
`curl -s 127.0.0.1:8080/api/v1/health` reports as `"work":true`. While the node is in initial block
download, it reports `"node":"ibd"`.

## Point a Miner at the Pool

In the miner's pool settings:

* **URL:** `stratum+tcp://<host>:3333`, the solo pool's Stratum V1 port.
* **Username:** `<bc1 address>.<worker>`, your address, a dot, and a name for this device, such as
  `bc1q….bitaxe1`. A block the device finds pays that address in its coinbase.
* **Password:** `x` or empty for none, or a fleet password of 8 characters or more to keep your fleet
  page private ([private fleets](mining.md#private-fleets)).

For Stratum V2, use `stratum2+tcp://<host>:3334/<authority key>` instead. The pool logs its
authority key at startup, on the line `SV2 authority key`, and the portal's overview shows it.
[Mining](mining.md) describes every option a username takes.

A miner on another machine needs the Stratum and portal ports open in the host's firewall. Never
expose the node's RPC (8332) or ZMQ (28332) port beyond loopback.

## Watch It Mine

Open `http://<host>:8080` and enter the device's full username, `<address>.<worker>`. If you set a
fleet password, enter it in **Fleet password**. Select **Look up** to see all workers using that
address and fleet password. The fleet page shows each worker's status, hashrate, and best share.
Open a worker to see its odds of finding a block.

Solo mining is a lottery: a small miner may never find a block, and nothing guarantees one.
