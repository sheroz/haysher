# Pools and Modes

One Haysher instance can run solo, pooled, and hybrid pools side by side. Each pool has its own
Stratum listeners, fees, and reward split. The **finder** is the miner who finds a block. The
`finder` setting determines how much the block pays that miner directly in its coinbase transaction.

## Solo, Pooled, and Hybrid

| Mode | `finder` | Who receives the reward after fees? |
| --- | --- | --- |
| Solo | `percent = 100` | The finder receives the entire amount directly. |
| Pooled | `percent = 0` or a fixed zero | The pool shares the entire amount among miners according to their recent work. |
| Hybrid | A percentage between 0 and 100 or a positive fixed amount | The finder receives a direct payment and can also earn a share of the remainder. |

You can also let each worker choose its own finder part. The portal shows the allowed range and
the default. The API reports `kind` as `personal` for these pools. See [Personal Parts](#personal-parts).

**The operator holds the shared funds in the pool wallet** until Haysher pays miners in batches.
Without [`[payouts]`](configuration.md#payouts), Haysher records balances but sends no payouts.
The coinbase pays the finder at the address in the miner's username.

## Pools

Define at least one `[[pools]]` entry. The portal lists pools in configuration order. These are the
three entries in [config/mainnet.toml](../../config/mainnet.toml).

```toml
[[pools]]
id = "solo"
name = "Solo"
v1 = "0.0.0.0:3333"
v2 = "0.0.0.0:3334"
finder = { percent = 100 }

[[pools]]
id = "pooled"
name = "Pooled"
v1 = "0.0.0.0:4333"
v2 = "0.0.0.0:4334"
finder = { percent = 0 }

[[pools]]
id = "hybrid"
name = "Hybrid"
v1 = "0.0.0.0:5333"
v2 = "0.0.0.0:5334"
finder = { percent = 33.33 }
```

To switch from solo to hybrid in this example, change the Stratum V1 port from 3333 to 5333 and
reconnect. For Stratum V2, change the port from 3334 to 5334.

| Key | Required | Meaning |
| --- | --- | --- |
| `id` | yes | 1 to 32 lower-case letters, digits, and `-`, never `fleet`; stored with every block, share, balance, and worker handle |
| `name` | no | What the portal calls the pool, up to 64 characters; the id when unset |
| `v1`, `v2` | at least one | The Stratum V1 and V2 listen addresses; a protocol left out has no listener |
| `public_v1`, `public_v2` | no | The port miners reach, when a proxy or port forward differs from the listener's; only beside its listener |
| `finder` | yes | The [finder part](#the-finder-part), paid directly to the miner who finds a block |
| `personal` | no | The range of finder parts a worker can choose from |
| `fees` | no | The pool's own fee outputs, in place of the global `[[fees]]`; `fees = []` for none |
| `accounting` | no | The pool's own [PPLNS window](#the-pplns-window), set by `window_multiplier` and `window_min_work` |
| `coinbase` | no | The pool's own `worker_names` and `worker_names_opt_in` |

* Enable V1, V2, or both. Each listener on the same IP address needs a different port. See
  [Configuration](configuration.md#pools) for details on wildcard addresses.
* Changing a pool's `id` starts a new pool with new worker handles and an empty accounting window.
  If you rename the ID or remove the pool, the portal still lists its blocks and balances under
  the old ID. To change only the display name, edit `name`.
* Changes to fees, the finder part, or the accounting window apply to new jobs after a restart.
  Haysher keeps the original terms for shares it has already recorded.

## The Finder Part

The **finder part** is the amount paid directly to the finder. You can express `finder`, fees,
and the bounds of `personal` in any of three forms.

* `percent`: a percent of the block's whole reward, from 0 to 100, to four decimal places, as
  `{ percent = 33.33 }`.
* `btc`: a fixed amount, to eight decimal places, as `{ btc = 0.5 }`.
* `sats`: a fixed amount in whole satoshis, as `{ sats = 10_000_000 }`.

A fixed amount stays the same when the block subsidy halves. A fixed `finder` must be 0 or at least
330 sats, the dust limit of a P2TR output. For a percentage below 100%, the finder percentage and
all percentage fees must add up to less than 100%.

### How a Block's Reward Is Split

The block reward includes the block subsidy and transaction fees. Haysher calculates percentages
from that **full reward**. For example, with a 1% pool fee and a 30% finder part, the finder receives
30% directly and the pool shares the remaining 69% by work.

1. Apply each configured fee in order, up to the amount still available.
2. The amount left after fees is the **miner portion**. Cap the configured finder part at that amount.
3. Allocate the rest to the pool wallet as the **pool output**.
4. If both outputs are positive, check the pool output first. If it falls below the wallet's dust
   limit, add it to the finder's payment. Otherwise, if the finder's payment falls below its
   address's dust limit, add it to the pool output.

The coinbase lists the finder's address first, then `[addresses] pool_wallet`, then the fee outputs.
Haysher omits the finder or pool output when its amount is zero and always includes each fee output.

* On a solo pool, the finder can spend the reward after 100 confirmations. Haysher counts solo
  shares for statistics only.
* On a pooled pool, every coinbase pays the pool wallet, so connections share one job, unless the
  pool writes worker names into its blocks.
* On a hybrid pool, the finder's work stays in the window, so the finder also takes its share of the
  pool output. A miner's expected return per unit of work is then the same as on a pooled pool; only
  its variance differs.
* The fleet and worker pages show the odds of a block on a pool that can pay a finder, and a share
  of the window on a pool that can pay a pool output.

## Personal Parts

Set `personal` to let miners choose a finder part for each worker. This example allows 0% to 50%
and defaults to 33.33%. A miner can request 50% by using `<address>.<worker>+50`.

```toml
[[pools]]
id = "split"
name = "Your split"
v1 = "0.0.0.0:6333"
v2 = "0.0.0.0:6334"
finder = { percent = 33.33 }
personal = { min = { percent = 0 }, max = { percent = 50 } }
```

* Each bound is a portion, as `finder` is; left out, `min` is 0% and `max` is 100%. The two bounds
  may be in different forms, such as `min = { sats = 100_000 }` beside `max = { percent = 25 }`.
* A worker chooses its part after a `+` in its username, as `<address>.<worker>+50`, `+0.5btc`, or
  `+50000000sats` ([mining](mining.md#the-username)). Workers that omit this option use `finder`.
* A part outside the range is paid at the nearer bound. The clamp runs per job, in satoshis of that
  job's reward: the part is raised to `min`, then lowered to `max`, so `max` wins where a percent
  bound and a fixed one cross.
* On a pool without `personal`, a part in the username is accepted and has no effect: every worker
  gets `finder`.
* The worker page shows the part its coinbase pays for a block found now.

[The window](#the-pplns-window) weighs each share by what its job leaves to the pool, so every part
earns the same in expectation: choosing a part changes variance, not return. `max` keeps the pool
shared: where most of the window's work asks for a high part, other workers' blocks pay the pool
little, so a worker that asks for 0% is paid mostly from blocks it finds itself.

## Fees

`[[fees]]` lists the fee outputs every block pays after the miner portion, in order:

```toml
[[fees]]
name = "operator"
address = "bc1q…"
percent = 1.0
```

* Each fee has a `name`, which the portal shows, an `address`, and a portion of the whole reward. A
  percent is rounded down to the satoshi. A fixed amount is at least its address's dust limit.
* The fees' percents total less than 100%. Each fee is capped at what the fees before it leave.
* List as many as needed, or none, as the default config does, to give the miner portion the whole
  reward. Each output adds about 31 bytes to the coinbase, which the node leaves little room for, so
  keep the list short.
* A pool may list `[[pools.fees]]` of its own, which replaces the global list whole, or set
  `fees = []` for none.

The portal names each pool's fees by name and portion, never by address.

## The PPLNS Window

Haysher uses **Pay Per Last N Shares (PPLNS)** to divide the pool output. Each pool tracks a window
of recent accepted work. A miner's share of that work determines their share of the pool output.
Haysher weights each share by its assigned difficulty and the fraction its job contributes to the pool.

```toml
[accounting]
window_multiplier = 2.0
window_min_work = 0.0
maturity_buffer = 0
```

* The window covers the last W of accepted work, W = max(`window_multiplier` × the network
  difficulty of the solved job, `window_min_work`), in difficulty-1 shares. `window_multiplier`
  defaults to 2; `window_min_work` has no default. The floor exists for regtest, where twice the
  network difficulty is a fraction of one share.
* A pool may set either key under `[pools.accounting]`, each falling back to `[accounting]`.
  `maturity_buffer` is global only.
* A share counts the work of the target it was assigned, not the difficulty its hash happened to
  reach. On V1 a vardiff change never alters that credit; on V2 a share is credited at the easier of
  its job's target and the channel's current one.
* Each share's work is weighted by its job's contribution: the pool output over the miner portion of
  the job it was mined on. On a pooled pool every share counts in full. On a hybrid pool at 33.33%
  with no fees, every share counts two thirds, so the window holds 1.5 times as much plain work. A
  share whose job pays no pool output earns nothing from any window and is not journaled.
* The window is fixed when a block's solution share is journaled. It walks back from that share,
  inclusive, until W is covered, crediting the oldest share only the part W still needs. A window
  holding less than W, as after a pool's first start, divides by what it holds.
* Each address gets its floor of the pool output by its credited work, with the satoshis the floors
  leave going one each by largest remainder, ties to the lower address. Workers paying one address
  are credited together.
* A pooled or hybrid share is written to the journal before the miner hears it was accepted. If the
  journal cannot commit, pooled credit stops until the pool restarts; solo mining carries on.

A window has no round: it never resets on a block, so joining or leaving at any moment gains
nothing.

## Worker Names in Blocks

`[coinbase] tag` is what block explorers show as the pool's name: 1 to 32 printable ASCII
characters, `/haysher/` when unset. It is global.

Two flags decide whether a block also names the worker that found it, as `Mined by <worker>/` after
the tag:

| `worker_names` | `worker_names_opt_in` | A worker's name in its blocks |
| --- | --- | --- |
| `false` | `false` | Never, the default |
| `false` | `true` | When the worker adds `+name` to its username |
| `true` | `false` | Always |
| `true` | `true` | Refused at startup |

* Set either under `[coinbase]` for every pool, or under a pool's `[pools.coinbase]` for that pool.
  The refusal applies after the fallback, so a pool that sets `worker_names_opt_in` under a global
  `worker_names = true` must also set `worker_names = false`.
* The name is the worker name after the address's dot, without the options, cut to 32 characters. A
  worker mining as a bare address has none, and its blocks carry the tag alone.
* A name that matches another pool's tag, from the list the release ships in
  [pool-tags.json](../../src/mining/pool-tags.json), regardless of case, is not written either: its
  blocks carry the tag alone. The worker still mines under it.
* A name written to a block stays on the chain for good, beside the finder's address where the pool
  pays a finder. That is why both flags are off by default.

## Balances and Payouts

Haysher credits the pool output to the addresses in the PPLNS window. The finder's direct payment
is already in the block's coinbase and stays separate from these balances.

* An allocation is pending from the block onwards, and becomes an available balance once the block
  has more than 100 + `maturity_buffer` confirmations. The overview states the number.
* If a block leaves the chain, its allocations are reversed, and restored if it returns. If a
  balance it credited was already reserved or paid, its credits stand instead, and payouts pause
  until the operator lifts the pause ([When Payouts Pause](operations.md#when-payouts-pause)).
* Without `[payouts]`, balances accrue and are kept, and nothing is paid. The overview says payouts
  are not enabled.

With [`[payouts]`](configuration.md#payouts), Haysher checks for eligible balances every `interval_secs`.
This **mainnet example** asks Bitcoin Core for a fee estimate targeting confirmation within six blocks.

```toml
[payouts]
wallet = "payouts"
threshold_sats = 100_000
interval_secs = 60.0
outputs_per_batch = 100
confirmation_target = 6
fee_rate_cap = 10.0
```

On **regtest**, replace `confirmation_target = 6` with `fee_rate = 2.0` to specify a rate in sat/vB.

* `wallet` is a Bitcoin Core wallet on the primary node, which holds the pool wallet's key and
  nothing else.
* An address is paid once its available balances in every pool together reach `threshold_sats`, at
  least 330. A smaller balance carries forward and never expires.
* Each batch is one transaction paying each address its whole balance in one output, up to
  `outputs_per_batch` addresses (at most 1,000) in address order, with the change back to the pool
  wallet.
* Miners are paid in full. The transaction fee comes from the operator's fee reserve, which
  `haysher reserve credit <sats> --config <file>` credits with funds put in the payout wallet.
  The batch pays `fee_rate` sat/vB on regtest, or on mainnet the node's fee estimate for
  `confirmation_target` blocks, or the node's minimum if that is higher. A rate above `fee_rate_cap`, a
  mainnet node with no estimate, or a reserve too small defers it.
* A batch is confirmed at 6 confirmations. A batch is sent once: after a crash or an RPC timeout the
  pool sends the same signed transaction again, never a second payment.
* At startup the pool checks its books against the payout wallet before paying, and halts payouts if
  they disagree.

Miners can check their balances on the portal with a token from the operator.
`haysher token issue <address> --config <file>` prints the token once. Haysher stores only its hash.
For wallet setup, the fee reserve, and signing batches with an encrypted wallet, see
[The Payout Wallet](operations.md#the-payout-wallet).
