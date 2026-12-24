# Mining

To connect a miner, choose a pool on the operator's web portal and copy its Stratum URL.
Use your Bitcoin payout address and a worker name as the username, for example
`<address>.bitaxe1`. You can use the same username to [find your fleet](#finding-your-fleet).

## Connecting

Each pool's setup card shows its fees, reward split, and available protocols. If your miner asks
for the host and port separately, copy them from the rows below the URL. The Stratum V2 URL already
includes the pool's [authority key](#stratum-v2). A V2 miner with separate fields needs it entered too.

The [mainnet example](../../config/mainnet.toml) uses these ports. Operators can change them and
enable Stratum V1, V2, or both for each pool.

| Pool | Stratum V1 | Stratum V2 |
| --- | --- | --- |
| Solo | `stratum+tcp://<host>:3333` | `stratum2+tcp://<host>:3334/<authority key>` |
| Pooled | `stratum+tcp://<host>:4333` | `stratum2+tcp://<host>:4334/<authority key>` |
| Hybrid | `stratum+tcp://<host>:5333` | `stratum2+tcp://<host>:5334/<authority key>` |

To switch pools, reconnect to the new pool's URL. Before joining a pooled or hybrid pool, check
the portal's **Payouts** card. If payouts are disabled, Haysher tracks your shared balance until
the operator enables payouts. Any direct payment for finding a block still goes to your address.
See [Pools and Modes](pools-and-modes.md) for the reward rules.

On a Bitaxe, AxeOS may warn that your address receives only part of the reward or none at all.
AxeOS checks how much the coinbase transaction pays your address directly. The shared portion
goes to the pool wallet. Haysher credits your balance according to your recent work in the
[PPLNS window](pools-and-modes.md#the-pplns-window).

## The Username

Give each device a distinct worker name so you can track it in the portal. The full username
format includes an optional fleet password and worker options.

```text
<address>[.<worker>][#<password>][+<option>]...
```

* **Address** — Use a standard Bitcoin address on the pool's network for direct payments and pooled
  balances. A regtest chain with `mainnet_addresses` enabled also accepts a mainnet address.
* **Worker name** — Use up to 64 letters, digits, dots, hyphens, or underscores. For example,
  `rack.1` is one worker name. Mining accepts a bare address, but the portal requires a worker name
  for lookups.
* **Fleet password** — See [Private Fleets](#private-fleets) for where to enter it on each protocol.
* **Options** — Prefix each option with `+`. You can combine a finder part and `+name` in either order.

The **finder part** is the amount paid directly to you when this worker finds a block. If the pool
lets you choose it, the setup card shows the allowed range and the default.

| Option | Example | Effect |
| --- | --- | --- |
| A finder part, as a percent | `+50`, `+12.5` | On a pool with a personal range, the part of a block this device keeps; a percent to at most four decimal places |
| A finder part, in BTC | `+0.5btc` | The same, as a fixed amount, to at most eight decimal places |
| A finder part, in satoshis | `+50000000sats` | The same, in whole satoshis |
| `name` | `+name` | On a pool that offers it, writes the worker name into the blocks this device finds |

For example, `<address>.bitaxe1+50+name` requests a 50% finder part and asks the pool to include
`bitaxe1` in blocks this device finds.

* If you request a valid amount outside the pool's range, Haysher uses the nearest limit. For
  example, if the maximum is 50%, `+75` gives you 50%. If the operator disables personal choices,
  every worker uses the pool's default.
* On a pool that writes no worker names, `+name` writes nothing, and the worker page says so. A name
  written to a block stays on the chain for good, beside the finder's address where the pool pays a
  finder.
* Options are read when the device authorizes (V1) or opens its channel (V2). To change one, change
  the username and reconnect.
* The pool knows a device by its username without the options, so a device that changes them keeps
  its statistics, its page, and its fleet.

If the pool refuses your username, check the address and network, the worker name, and the length
of any password after `#` (at least 8 characters). Use each option once. Empty or unknown options,
invalid amounts, and excess decimal places cause a refusal. Write `+50` for 50% and `+0.5btc` for
half a bitcoin. The parser rejects `+50%` and `+0.5BTC`.

## Private Fleets

Without a fleet password, a device is in its address's open fleet: anyone who knows the address can
open its fleet page, by mining under it and looking that username up. A fleet password makes the
fleet private. Set the same one on every device that should share the page:

* **Over V1**, in the password field, as most firmware offers it: `garage-pass` or
  `garage-pass,d=512`. A `d=N` or `fixed-d=N` part is a difficulty option, not the password. What is
  left counts as no password when it is empty, `x`, or shorter than 8 characters, as most devices ship.
* **Over V2**, which has no password field, after a `#` in the username, before any options:
  `<address>.<worker>#garage-pass+name`. It takes at least 8 characters and no `+`, which starts the
  options. It works over V1 too, but a V1 device may not set both forms.

A private fleet's page lists the devices that set its password, and its blocks and counts are theirs
alone; the open fleet's page neither lists nor counts them. A device with the same address and
another password is in a fleet of its own, and the pool never keeps the password itself: it is used
to make the fleet's handles, and kept out of every log, page, and URL. On the stats page a private
fleet shows no address.

A firmware that shows the username in its own interface or logs, as AxeOS does on the device's
network, shows the password there too; one that masks the password field does not.

## Stratum V1

V1 is line-delimited JSON over plain TCP. The pool handles `mining.subscribe`, `mining.authorize`,
`mining.submit`, `mining.configure`, `mining.suggest_difficulty`, and `mining.extranonce.subscribe`.

* **Password:** a fleet password, if it carries one ([Private fleets](#private-fleets)); the pool
  checks nothing else. A `d=N` in it sets the starting difficulty, as `d=512` or `x,d=512`.
  `mining.suggest_difficulty` does the same, and also re-seeds the difficulty once work has started.
  Either is held within the pool's difficulty bounds.
* **Fixed difficulty, on a test chain only:** `fixed-d=N` in the password, as `fixed-d=10000` or
  `x,fixed-d=10000`, holds the share difficulty at N for the session: vardiff never moves it, and
  `mining.suggest_difficulty` is answered with an error while it holds. N must lie within the pool's
  difficulty bounds; a value outside them, one that is not a positive number, a second `fixed-d=`, or one
  beside a `d=` refuses the authorization with the reason. On any other chain the pool refuses it, so no
  miner can hold a difficulty far below its rate. A reconnect applies the password again.
* **Version rolling:** `mining.configure` grants BIP 310 version rolling within BIP 320's bits,
  which ESP-Miner firmware such as AxeOS uses.
* A connection that has not authorized within `[stratum] authorize_timeout_secs` is closed (over V2,
  one that has opened no channel).

## Stratum V2

V2 is binary and encrypted: every connection opens with a Noise handshake, in which the pool
presents a certificate signed by its authority key. A miner that pins that key knows it is talking
to this pool, and no one on the path can read or alter what it sends.

* **The authority key** is in the V2 URL, after the last `/`. The overview shows it with a Copy
  button, and the pool logs it at startup on the line `SV2 authority key`. On a Bitaxe, enter it in
  AxeOS's authority-key field, beside the V2 host and port.
* The pool generates the key on its first run and keeps it in its data directory. If the operator
  replaces it, every V2 miner must pin the new one. A planned change is announced on the overview,
  under the key, with the new key and the day it takes over. Keep the current key until that day:
  from then on, a miner pinned to the old key cannot connect until you enter the new key or the new
  V2 URL.
* **The username** goes in the channel's user identity, in the same form as V1's. V2 has no password
  field, so a fleet password goes in the username, after a `#`.
* The pool accepts standard channels, the fit for Bitaxe-class devices, and extended channels, which
  software miners and proxies use, up to 64 on one connection. Group channels and job declaration are not
  supported.
* The nominal hashrate a channel claims when it opens sizes its first target, for one share per
  share interval. UpdateChannel re-sizes it. Without a claim, the channel starts at the pool's
  floor, or at the difficulty of the channel's `max_target`, the easiest target the miner accepts, if
  that is higher.

## Difficulty

Haysher adjusts share difficulty for each V1 connection and each V2 channel. The
`share_interval_secs` setting controls the target time between shares, 10 seconds in the examples.

* It starts at the miner's hint, or at the floor without one, within `[vardiff]`'s `floor` and
  `ceiling`.
* It retargets once about ten shares' worth of work has arrived, or ten intervals after its last
  retarget, whichever is first, so a miner that slows or goes quiet is eased.
* Each retarget aims at the difficulty that would have given one share per interval. An aim within 15%
  of the current difficulty changes nothing; otherwise the difficulty moves halfway to the aim,
  geometrically, and at most four times up or down.

A share is credited at the difficulty its job assigned, never at the difficulty its hash happened to
reach. On V2, a share is checked and credited at the easier of its job's target and the channel's current
one, so a share in flight when the difficulty rises still counts.

## What the Portal Shows

The portal is at `http://<host>:8080` unless the operator serves it elsewhere ([the web
portal](frontend.md)). Its pages need JavaScript.

### Finding Your Fleet

Enter a device's full username, `<address>.<worker>`, on the overview, with its fleet password if
it sets one, in the password field or after a `#`. If that worker has mined here in any pool, the
portal opens the fleet page of its address, `/fleet.html#<handle>`: the private fleet of that password,
or the open fleet without one. Pasted options are ignored, and an address alone opens nothing. A
wrong password finds nothing. Lookups are limited per IP address per minute.

The handle is opaque: it contains neither the address nor the password. Bookmark the fleet page; the
browser also remembers it as "My fleet" in the header. Anyone holding the link sees the fleet, its
address, and its worker names. An open fleet's page says how to make it private.

### Reading Shares

**Assigned difficulty**, on a worker's page under "Connection and refusals", is the threshold the pool
set for a connected worker; a share below it is refused. Connections sharing a username show the last
target assigned to that username.

**Last share difficulty** shows what the latest accepted share achieved. **Last accepted** gives its
age and, on a multi-worker fleet, the worker when known. A refusal leaves both unchanged. After a
restart or when idle data expires, the pool may know only the period in which it accepted that share.

**Hashrate · 10 min** shows once a device has sent 10 shares, about a minute or two after it
connects; until then it reads "measuring". Until its 10 minutes have passed, it is the average so far,
marked "filling".

**Best share · 24 h** covers completed reporting periods over the preceding day. **Best recorded**
can already include the current period. Both use the workers still listed by the pool, including
offline workers you hide. Changing the chart range leaves these readings and the odds unchanged.

### The Fleet Page

Every device mining to one address, in every pool, live:

* A card per pool the devices mine in: how many are online, the hashrate over 10 minutes, the best
  share, the shares accepted and refused, and the blocks found. On a
  pool that can pay a finder it shows the odds of a block; on one that can pay a pool output, the
  fleet's share of the window.
* The devices, by worker name: each one's miner type, status (online, idle, or offline with when it
  was last seen), hashrate, pool, best share, last share, and share of its pool's window. A row
  that several devices share, by mining with one username, says how many. An
  offline device stays listed for the operator's `keep_offline_days`, 7 by default; "Forget" hides
  one in this browser.
* A hash-rate chart over 1 hour, 24 hours, 7 days, or 30 days, and the fleet's blocks. Amber
  bars below the hashrate show refused shares by interval, summed across pools. The chart
  shows a total for the selected range.

When only one worker is listed, follow its link below the readings. For multiple saved fleets,
use **All fleets** or the address selector. Open **More fleet actions** to show or copy the full
address or remove the fleet from this browser. You can undo the removal until you leave the page.
A shared link stays unsaved until you save it.

### The Worker Page

One device, live, linked from its fleet page and from every block it found:

* Its miner type and protocols beside the worker name when this browser knows it, and the
  pool name and status at the head of the readings card.
* Its hashrate over 10 minutes, its last share's difficulty, its best share against the network
  difficulty, and its shares accepted and refused.
* On a pool that can pay a finder, its odds of a block per day, month, and year, and the median and
  average wait for one. Hybrid pools describe these as the odds of a finder's payout.
  Personal pools show block-finding odds alongside the worker's separate finder terms.
* On a pool that can pay a pool output, its share of the window, and about what a block found now
  would credit it.
* On a pool with a personal range, the part its coinbase pays for a block found now, and the part it
  asked for. On a pool that offers `+name`, whether its name is written.
* Its uptime, when it connected and was first seen, its assigned difficulty, its blocks, and a
  hash-rate chart.

The fleet and worker pages are kept out of search engines, since each is personal to one miner.

## Odds, Not Promises

Solo mining is a lottery. A block takes, on average, the network difficulty D times 2^32 hashes, so a
device of hashrate H finds one in t seconds with probability 1 − e^(−H·t / (D·2^32)). The worker
page quotes these odds from the device's 1-hour hashrate, marked "estimating" until that hour has
filled. Until then they take the longest window that has filled, the last 10 minutes' or the last
minute's. In a device's first minute none has filled, and the page shows no odds. The 24-hour figure
is never used: it would count the device's downtime. They are odds, not a forecast: a small miner may
never find a block, and nothing guarantees one, or any reward, ever.

The window figure on a pooled or hybrid pool is an estimate too. It is credited only if the pool
finds a block, and it is never a balance.
