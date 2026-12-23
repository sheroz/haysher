"""A Compose regtest node under its own project name and ports, so runs can sit side by side."""

import contextlib
import fcntl
import itertools
import os
import pathlib
import socket
import subprocess
import tempfile
import tomllib
import uuid

from chain import Chain

E2E = pathlib.Path(__file__).parent
ROOT = E2E.parents[1]
COMPOSE_FILE = E2E / "docker-compose.yml"
# The fixed-target node of test_fixed_chain.py, built with -fixedbits and -fixedsubsidy.
FIXED_COMPOSE_FILE = E2E / "docker-compose.fixedbits.yml"
REGTEST_CONFIG = tomllib.loads((ROOT / "config" / "regtest.toml").read_text())
WALLET = tomllib.loads((E2E / "wallet.toml").read_text())
PAYOUT_WALLET = REGTEST_CONFIG["payouts"]["wallet"]
MINERS_WALLET = "miners"
# The payout wallet's passphrase where a test encrypts it, as mainnet's is; it guards nothing.
PAYOUT_PASSPHRASE = "regtest-payouts"
FUNDER_WALLET = "funder"


def _own_ports():
    """The ports of a block no other process issues from, over and over. The process claims the block by keeping
    its first port bound, which the system releases when the process ends, however it ends. The blocks lie below
    the range systems take an outgoing connection's port from, and hold none of live.py's fixed ports."""
    for first in range(20_000, 28_000, 250):
        with socket.socket() as claim:
            try:
                claim.bind(("127.0.0.1", first))
            except OSError:
                continue
            yield from itertools.cycle(range(first + 1, first + 250))
    raise AssertionError("every block of ports is claimed")


_ports = _own_ports()


def free_port():
    """A port free now, which neither another run or worker nor an outgoing connection takes before the caller
    listens on it, or while a pool restarts."""
    for port in _ports:
        with socket.socket() as probe:
            # As the pool's listeners: a port whose last connections are still closing is free.
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            with contextlib.suppress(OSError):
                probe.bind(("127.0.0.1", port))
                return port


def build(compose_file=COMPOSE_FILE):
    """Builds the node image of `compose_file`. Run it before starting nodes, which never build. The fixed-target
    node's is not built here: it builds from source, for many minutes, with a jobs count of its own (run.sh)."""
    if compose_file == FIXED_COMPOSE_FILE:
        images = subprocess.run(
            ["docker", "compose", "-f", compose_file, "config", "--images"], check=True, capture_output=True, text=True
        ).stdout.split()
        missing = [
            image for image in images
            if subprocess.run(["docker", "image", "inspect", image], capture_output=True).returncode
        ]
        assert not missing, f"no {', '.join(missing)} image: build it with tests/e2e/run.sh first"
        return
    # One build at a time, so xdist workers starting together stay off each other.
    with open(pathlib.Path(tempfile.gettempdir()) / "haysher-e2e-build.lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        subprocess.run(["docker", "compose", "-f", compose_file, "build", "--quiet"], check=True)


class RegtestNode:
    compose_file = COMPOSE_FILE

    def __init__(self, project, rpc_port, zmq_port):
        self.project = project
        self.rpc_port = rpc_port
        self.zmq_port = zmq_port
        node = REGTEST_CONFIG["node"]
        self.chain = Chain(f"http://127.0.0.1:{rpc_port}", node["rpc_user"], node["rpc_password"])

    @classmethod
    def fresh(cls):
        """A node with a unique project name on free ports."""
        return cls(f"haysher-e2e-{uuid.uuid4().hex[:8]}", free_port(), free_port())

    @property
    def container(self):
        """The node's container, as Compose names it."""
        return f"{self.project}-bitcoind-1"

    def environment(self):
        """The variables its Compose file reads."""
        return {"RPC_PORT": str(self.rpc_port), "ZMQ_PORT": str(self.zmq_port)}

    def compose(self, *args):
        return subprocess.run(
            ["docker", "compose", "-p", self.project, "-f", self.compose_file, *args],
            env={**os.environ, **self.environment()},
            check=True,
            capture_output=True,
            text=True,
        )

    def up(self):
        """Starts the node and returns once its RPC answers."""
        self.compose("up", "--detach", "--wait", "--no-build")

    def down(self):
        self.compose("down", "--volumes", "--remove-orphans")

    def stop(self):
        """Stops the node. Its datadir is tmpfs, so up() afterwards starts a fresh chain."""
        self.compose("stop")

    def pause(self):
        """Freezes the node: RPC calls hang instead of being refused."""
        self.compose("pause")

    def unpause(self):
        self.compose("unpause")

    def logs(self):
        return self.compose("logs", "--no-color").stdout

    def address(self, role):
        """The test wallet's address for `role`, derived by the node from the descriptor."""
        return self.address_at(WALLET["index"][role])

    def miner_address(self, n):
        """The address of the `n`th simulated miner."""
        first, last = WALLET["index"]["simulated_miners"]
        assert first + n <= last, f"the test wallet has {last - first + 1} simulated miners"
        return self.address_at(first + n)

    def wallet(self, name):
        """The node's wallet `name`, at its own RPC endpoint."""
        node = REGTEST_CONFIG["node"]
        return Chain(f"{self.chain.url}/wallet/{name}", node["rpc_user"], node["rpc_password"])

    def create_wallets(self):
        """Creates the payout wallet, holding the pool wallet's key alone, and a watch-only wallet over the
        miners' addresses, the Bitaxe's, puntominer's, and the simulated miners', for the tests to read.
        Neither holds the fee addresses. Both scan the chain from its start. A third wallet, of random keys,
        funds the payout wallet as an operator would (`fund_payouts`)."""
        index = WALLET["index"]
        pool_key = WALLET["descriptor"].split("#")[0].replace("/*)", f"/{index['pool_wallet']})")
        self.chain.call("createwallet", PAYOUT_WALLET, False, True)
        self._import(PAYOUT_WALLET, [pool_key])
        first, last = index["simulated_miners"]
        miners = [index["bitaxe"], index["puntominer"], *range(first, last + 1)]
        self.chain.call("createwallet", MINERS_WALLET, True, True)
        self._import(MINERS_WALLET, [f"addr({self.address_at(n)})" for n in miners])
        self.chain.call("createwallet", FUNDER_WALLET)

    def funder_address(self):
        """An address of the funding wallet. Blocks mined to it advance the chain without paying the payout
        wallet, which then holds no coinbase but the pool's, as startup reconciliation requires."""
        if not hasattr(self, "_funder_address"):
            self._funder_address = self.wallet(FUNDER_WALLET).call("getnewaddress")
        return self._funder_address

    def fund_payouts(self, btc):
        """Sends `btc` to the payout wallet from the funding wallet, as an operator funds it, and confirms it.
        The funding wallet's coins are mined first: up to 50 BTC for each block that matures."""
        self.chain.mine(101, self.funder_address())
        funder = self.wallet(FUNDER_WALLET)
        # Regtest has no fee estimates: a rate of 2 sat/vB.
        pool_wallet = self.address("pool_wallet")
        funder.call("sendtoaddress", pool_wallet, btc, "", "", False, False, None, "unset", None, 2)
        self.chain.mine(1, self.funder_address())

    def encrypt_payouts(self):
        """Encrypts the payout wallet, which then stays locked, as on mainnet, until `unlock_payouts`."""
        self.wallet(PAYOUT_WALLET).call("encryptwallet", PAYOUT_PASSPHRASE)

    def unlock_payouts(self, seconds=60):
        """Unlocks the encrypted payout wallet for `seconds`, as the operator does for a batch."""
        self.wallet(PAYOUT_WALLET).call("walletpassphrase", PAYOUT_PASSPHRASE, seconds)

    def _import(self, wallet, descriptors):
        requests = [
            {"desc": f"{d}#{self.chain.call('getdescriptorinfo', d)['checksum']}", "timestamp": 0}
            for d in descriptors
        ]
        for result in self.wallet(wallet).call("importdescriptors", requests):
            assert result["success"], f"importdescriptors into {wallet}: {result}"

    def address_at(self, index):
        return self.chain.call("deriveaddresses", WALLET["descriptor"], [index, index])[0]

    def wallet_addresses(self):
        """Every address the test wallet gives a role or a simulated miner, derived once."""
        if not hasattr(self, "_wallet_addresses"):
            last = WALLET["index"]["simulated_miners"][1]
            self._wallet_addresses = self.chain.call("deriveaddresses", WALLET["descriptor"], [0, last])
        return self._wallet_addresses


class FixedNode(RegtestNode):
    """A fixed-target regtest node (docker-compose.fixedbits.yml): every block after genesis carries `bits`, and
    every block's subsidy is mainnet's current one. It has no wallet, and needs no block to leave IBD."""

    compose_file = FIXED_COMPOSE_FILE

    def __init__(self, project, rpc_port, zmq_port, bits):
        super().__init__(project, rpc_port, zmq_port)
        self.bits = bits

    @classmethod
    def fresh(cls, bits):
        """A node at `bits` with a unique project name on free ports."""
        return cls(f"haysher-e2e-fixed-{uuid.uuid4().hex[:8]}", free_port(), free_port(), bits)

    def environment(self):
        return {**super().environment(), "FIXED_BITS": self.bits}
