# Development

This page takes you from a fresh clone to a pool running on your machine and a passing test run, and shows
where the code lives and which rules a change keeps. [Contributing](contributing.md) says how to propose a
change, and the [architecture pages](architecture/README.md) explain how the code works.

## What You Need

| Tool | For |
| --- | --- |
| Rust, stable, with `rustfmt` and `clippy` | Building and the Rust tests. The crate uses edition 2024. |
| Docker with Compose | The end-to-end suite and a local regtest chain: Bitcoin Core runs in containers. |
| Python 3.14 or newer | The end-to-end suite, in a virtual environment with the pinned packages of [requirements.txt](../../tests/e2e/requirements.txt). Some of its tests fail on older releases. |
| Google Chrome | The browser suite, which drives the portal's pages headless with the host's own Chrome. |
| Node.js | `markdownlint-cli2`, run with `npx`. |

CI runs on Ubuntu 24.04, and the suite is developed on Linux. Ubuntu 24.04's own Python is 3.12; the
[deadsnakes PPA](https://launchpad.net/~deadsnakes/+archive/ubuntu/ppa) has 3.14:

```sh
sudo add-apt-repository ppa:deadsnakes/ppa
sudo apt install python3.14 python3.14-venv
```

Then run the suite with `E2E_PYTHON=python3.14` the first time, as under [Tests](#tests). Once `.venv`
exists, Playwright, one of its packages, installs Chrome and what it needs on Debian or Ubuntu:
`sudo .venv/bin/playwright install --with-deps chrome`.

## Building

```sh
cargo build --release --locked
```

The binary is `target/release/haysher`. Its version names the commit it is built from, as
`0.2.0+1a2b3c4d`, and ends in `-dirty` when its sources (`src/`, `web/src/`, `web/site.json`, `Cargo.toml`,
`Cargo.lock`, `build.rs`) differ from that commit ([build.rs](../../build.rs)).
The workspace also holds [sv2-testclient/](../../sv2-testclient/), the end-to-end suite's Stratum V2 client;
`--workspace` builds it too.

## Running a Pool on Regtest

[config/regtest.toml](../../config/regtest.toml) runs every mode, pooled and hybrid payouts included,
against a throwaway regtest chain. Set up the Python environment once (as under [Tests](#tests)), then:

```sh
.venv/bin/python tests/e2e/live.py up
cargo run --release -- serve --config config/regtest.toml
```

`live.py up` starts Bitcoin Core in Docker on the config's ports, creates the payout wallet and funds it,
and prints the chain's tip and a regtest address for each role. Every `up` starts a fresh chain.

* **The portal** is at `http://localhost:8080`; the metrics are at `http://127.0.0.1:9100/metrics`.
* **A miner** connects over Stratum V1 to `stratum+tcp://<this host>:3333` (solo), `4333` (pooled), or
  `5333` (hybrid), with the username `<address>.<worker>`, the address one that `live.py up` printed. V2
  listens one port above each, and the pool logs the authority key a V2 miner pins on the line
  `SV2 authority key`. The config's share floor, `[vardiff] floor = 1.0`, suits a Bitaxe-class device;
  for a CPU miner, lower it in a copy of the config, such as `floor = 0.000001`, and every share it sends is
  a block, since regtest's block target is easier still.
* **A block** to move the chain without a miner, which gives miners a new template:

  ```sh
  docker exec haysher-live-bitcoind-1 bitcoin-cli -regtest -rpcuser=haysher \
    -rpcpassword=haysher generatetoaddress 1 <address>
  ```

Stop the pool with Ctrl-C and the chain with `.venv/bin/python tests/e2e/live.py down`. `live.py fleet-up`
starts three connected nodes instead and writes `data/regtest-fleet.toml` for a pool with secondary nodes;
`live.py fleet-down` stops them. The pool's data directory is `data/regtest/`, which git ignores; delete it
to start the pool's own records afresh.

## Working on the Web App

The binary embeds [web/](../../web/) as it was when it was built. To see an edit to the app on reload, serve
`web/src/` as it is against a running pool:

```sh
python3 web/serve.py --api http://localhost:8080
```

and admit the app's origin in the pool's config, `[api] allowed_origins = ["http://localhost:8000"]`.
[web/README.md](../../web/README.md) describes the app, its layout, and the rules it keeps.

## Tests

The unit tests sit beside the code they test, and [tests/serve.rs](../../tests/serve.rs) runs the built
binary:

```sh
cargo test --workspace --locked
```

The end-to-end suite in [tests/e2e/](../../tests/e2e/) drives the release binary on regtest, with Bitcoin
Core in Docker, real Stratum V1 and V2 clients, the Stratum V2 reference implementation's interop images, and
the portal in headless Chrome:

```sh
tests/e2e/run.sh
```

[run.sh](../../tests/e2e/run.sh) checks for Python 3.14, builds the release binaries and the Docker images
first, since they take minutes, longer than a test may wait, then sets up `.venv` if it is missing and runs
pytest with two workers. `E2E_PYTHON` names the Python that makes `.venv` where `python3` is older, such as
`E2E_PYTHON=python3.14 tests/e2e/run.sh`. Any pytest argument goes on the end:

| Command | What it runs |
| --- | --- |
| `tests/e2e/run.sh` | The default run, with 2 workers |
| `tests/e2e/run.sh -n 4` | The same, with 4 workers |
| `tests/e2e/run.sh tests/e2e/test_reports.py` | One file's tests alone |
| `tests/e2e/run.sh tests/e2e/<file>::<test>` | One test alone |
| `tests/e2e/run.sh -m load` | A marked group in place of the default run |
| `E2E_JOBS=2 tests/e2e/run.sh` | The default run, with cargo and the fixed-target node building on 2 jobs, for a host that runs hot |

A browser test may show `R` in the output and count as a `rerun`: Chrome drops a page's requests when a network
interface of the host changes, as when any Docker container starts or stops, so a test that fails after that
runs again, up to twice. Any other failure stands.

Each run records itself, whether it passes, fails, or is stopped:

| File | What it holds |
| --- | --- |
| `results/e2e/<run>.log` | The console output, with the pool's and the node's logs for each failed test |
| `results/e2e/<run>.xml` | pytest's JUnit report, with every test's outcome and time |
| `e2e-results.log` | A line for each run: its verdict, counts, duration, version, machine, and failed tests |
| `e2e-metrics.jsonl` | A JSON object for each run: the figures its tests recorded, and the time of each test that took a second or more |

`<run>` is the run's start time, such as `20260131-094500`, and opens its line in `e2e-results.log`, so
`grep Failed` there names the log to open. The last two files are the history. They are in `results/e2e/`
too, which git ignores, unless `HAYSHER_E2E_HISTORY` names another directory, in the environment or in
`tests/e2e/run.env` ([run.env.example](../../tests/e2e/run.env.example)). A run that never reaches a test,
as when the build fails, is not recorded, nor is pytest run without `run.sh`.

A test records a figure with pytest's `record_property`, a number or JSON text. The load run gives the
figures to follow over time: the default run's timings move with its workers and the machine's load, so
compare only runs with the same arguments on the same machine. This lists the load run's job fan-out, for
each version:

```sh
jq -r '.version as $v | .figures[]? | select(.fan_out_p99_ms) | "\($v) \(.fan_out_p99_ms) ms"' \
  results/e2e/e2e-metrics.jsonl
```

* CI does not run the suite: run it yourself before you send a change.
* Each test has 120 seconds ([pytest.ini](../../tests/e2e/pytest.ini)).
* The default run leaves out two marked groups. `-m load` runs 1,000 simulated workers against a pool, and
  `-m hardware` checks a Bitaxe on your LAN against a running pool; each file's docstring gives its
  settings.
* [test_fixed_chain.py](../../tests/e2e/test_fixed_chain.py) runs on a fixed-target test chain
  ([`[test_chain]`](configuration.md#test_chain)): a node built with `-fixedbits` and `-fixedsubsidy` from a
  public fork of Bitcoin Core, pinned by commit ([Dockerfile](../../tests/e2e/Dockerfile.bitcoind-fixedbits)).
  The first `run.sh` builds it from source, which takes many minutes; every other test uses the official
  release.
* A test that fails under `-n` but passes alone is likely timing on a loaded machine; one that fails alone
  is a real failure.
* [failpoint.rs](../../src/failpoint.rs) gives the crash-recovery tests points where the release binary
  stops, a commit fails, or a task panics, chosen by `HAYSHER_FAILPOINT`.

Builds and parallel runs load every core; on a laptop, watch its temperature and use fewer build jobs
(`E2E_JOBS=2 tests/e2e/run.sh`, or `CARGO_BUILD_JOBS` for cargo alone) or workers if it runs hot.

## Before You Send a Change

CI runs all of these but the end-to-end suite on every pull request; run them all first:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
npx markdownlint-cli2@0.23.2 "**/*.md"
python3 tests/references.py
tests/e2e/run.sh
```

`cargo deny check` needs cargo-deny: `cargo install --locked cargo-deny`.

## Where Things Live

| Path | What it holds |
| --- | --- |
| [src/](../../src/) | The engine; the [architecture overview](architecture/README.md) maps each module to its page |
| [tests/e2e/](../../tests/e2e/) | The end-to-end suite, its Compose files, and `live.py` |
| [tests/data/](../../tests/data/) | Captured mining and node fixtures the unit tests read |
| [sv2-testclient/](../../sv2-testclient/) | The end-to-end suite's Stratum V2 client |
| [web/](../../web/) | The portal's web app, which the binary embeds and any static host can serve |
| [config/](../../config/) | The default configs, for mainnet and regtest |
| [deploy/](../../deploy/) | Templates for running a pool under systemd, with backups, a tunnel, and monitoring |
| [docs/guide/](README.md) | This guide, which follows the code |

## The Rules a Change Keeps

[AGENTS.md](../../AGENTS.md) holds the project's rules, for people and AI agents alike. In short:

* **Rust style.** One merged `use` per crate, in three groups (standard library, external crates, this
  crate), and no glob imports outside a test module's `use super::*`. `cargo fmt` sorts within a group.
* **Markdown.** Every `*.md` file lints clean, at most 110 columns, with spaced table delimiter rows.
* **The web app.** A change a visitor can see is a change to `web/`. `web/build.py` and the binary's
  [site.rs](../../src/portal/site.rs) assemble pages by the same rules, and a test checks every file the
  binary serves against `build.py`'s output byte for byte, so a change to one is a change to the other.
* **The guide follows the code.** A change to a setting, an endpoint, a Stratum option, or a component
  updates its page of this guide in the same change. A new page goes into the list in the guide's
  [README](README.md), which sets its place in the website's sidebar; an architecture page goes into
  [architecture/README.md](architecture/README.md)'s list instead.
* **The changelog.** A change a user or an operator can see gets an entry in
  [CHANGELOG.md](../../CHANGELOG.md), under `## Unreleased` at the top; the first change after a release adds
  that heading.
* **The database.** A schema change adds the next numbered file to
  [migrations/](../../src/store/migrations/) and to `MIGRATIONS` in [store/mod.rs](../../src/store/mod.rs).
  It never changes the SQL of a migration a release has shipped, since databases already at that version
  never run it again.
