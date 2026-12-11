"""A fixed-target test chain (`[test_chain]`, `[admission]`, `[retention]`, and `[portal] public_addresses`) on
a node built with -fixedbits and -fixedsubsidy (docker-compose.fixedbits.yml). The chain's difficulty is 2^-20,
about 2,000 times regtest's, so the harness's CPU miners find a block in about 4,096 hashes while most shares are
no block.

A fresh chain gives work from genesis at the fixed bits, and the pool resource names the chain; a node at other
bits, or a stock one, is quarantined. Share difficulty is clamped to the chain's, and `fixed-d=` holds it; a
block below a share target harder than the chain's is still submitted. Mainnet usernames mine and look up as
their regtest form does; with `public_addresses = false` no public resource shows an address, whole or
shortened. Admission holds connections per address and in all, and sends a fast miner away, over V1 or V2.
Retention removes a fleet gone quiet, and its block's resource then says the record has expired. Every block
pays the fixed subsidy past regtest's 150-block halving. Every response passes the privacy scan."""

import re
import time

import pytest

import regtest
from clients.http import listed, short
from clients.sv1 import ConnectionClosed, StratumError, Sv1Client, Sv1Miner
from clients.sv2 import Sv2Client, Sv2Error, Sv2Miner
from regtest import FixedNode
from wait import wait_until

# Difficulty 2^-20 exactly: target 0xffff << 228.
BITS = "1f0ffff0"
DIFFICULTY = 2**-20
# Difficulty 2^-19: another tier's.
OTHER_BITS = "1f07fff8"
# The node's -fixedsubsidy, mainnet's since its 2024 halving.
SUBSIDY = 312_500_000
UNAUTHORIZED, LOW_DIFFICULTY = 24, 23
TEST_CHAIN = {"test_chain": {"bits": BITS}}


@pytest.fixture(scope="module")
def fixed_node():
    """A fixed-target node at BITS, shared by the module's tests; its chain only grows."""
    regtest.build(regtest.FIXED_COMPOSE_FILE)
    node = FixedNode.fresh(BITS)
    try:
        node.up()
        yield node
    finally:
        node.down()


@pytest.fixture
def fresh_fixed_node():
    """A fixed-target node at BITS of the test's own, at genesis."""
    regtest.build(regtest.FIXED_COMPOSE_FILE)
    node = FixedNode.fresh(BITS)
    try:
        node.up()
        yield node
    finally:
        node.down()


def overrides(*sections, **more):
    """TEST_CHAIN, with each of `sections` and `more` laid over it, a section's keys over the same section's."""
    merged = {section: dict(values) for section, values in TEST_CHAIN.items()}
    for section in [*sections, more]:
        for name, values in section.items():
            merged[name] = {**merged.get(name, {}), **values} if isinstance(values, dict) else values
    return merged


# BIP173 and BIP350, enough to give a regtest bech32 address its mainnet form.
CHARSET = "qpzry9x8gf2tvdw0s3jn54khce6mua7l"


def _polymod(values):
    generator = [0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3]
    check = 1
    for value in values:
        top = check >> 25
        check = (check & 0x1FFFFFF) << 5 ^ value
        for i in range(5):
            check ^= generator[i] if (top >> i) & 1 else 0
    return check


def mainnet(address):
    """A regtest bech32 or bech32m address in its mainnet form: the same witness program, under `bc`."""
    hrp, data = address.lower().rsplit("1", 1)
    assert hrp == "bcrt", address
    values = [CHARSET.index(c) for c in data[:-6]]
    constant = 1 if values[0] == 0 else 0x2BC830A3
    expanded = [ord(c) >> 5 for c in "bc"] + [0] + [ord(c) & 31 for c in "bc"]
    checksum = _polymod(expanded + values + [0] * 6) ^ constant
    return "bc1" + "".join(CHARSET[v] for v in values) + "".join(
        CHARSET[(checksum >> 5 * (5 - i)) & 31] for i in range(6)
    )


def every_form(address):
    """`address` in each form a page could show it: whole, as a fleet page shortens it, and as the stats list it."""
    return {address, short(address), listed(address)}


def test_chain(pool):
    response = pool.portal.api("/api/v1/pool")
    assert response.status == 200, response.body
    return response.json["test_chain"]


def health(pool):
    response = pool.portal.api("/api/v1/health")
    return response.status, response.json


def look_up(pool, username):
    return pool.portal.api("/api/v1/lookup", method="POST", body={"username": username})


def last_handle(pool):
    """The handle the pool gave the worker it authorized last."""
    return re.findall(r"V1 authorized.*handle=([a-z2-7]{16})", pool.logs())[-1]


def coinbase(node, block_hash):
    return node.chain.call("getblock", block_hash, 2)["tx"][0]


def test_the_mainnet_form_is_the_same_program():
    # BIP173's example program, in both forms.
    assert mainnet("bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080") == "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"


def test_a_fresh_chain_gives_work_at_its_bits_from_genesis(pool_factory, fresh_fixed_node, miner_username,
                                                           solution_forcer):
    chain = fresh_fixed_node.chain
    assert chain.call("getblockcount") == 0
    template = chain.call("getblocktemplate", {"rules": ["segwit"]})
    assert (template["bits"], template["coinbasevalue"]) == (BITS, SUBSIDY), "the node runs the fixed options"

    pool = pool_factory(node=fresh_fixed_node, overrides=TEST_CHAIN)
    assert wait_until(lambda: test_chain(pool)["subsidy_sats"], 10, "the template read") == SUBSIDY
    assert test_chain(pool) == {"bits": BITS, "difficulty": DIFFICULTY, "subsidy_sats": SUBSIDY, "first_block": None}
    status, body = health(pool)
    assert (status, body["checks"]["node"], body["checks"]["work"]) == (200, "healthy", True)

    # Work at height 1, with the fixed bits, though the tip is regtest's genesis from 2011.
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    assert miner.notify[6] == BITS
    assert miner.submit(miner.share()) is True, "most shares are no block"
    _, block_hash = solution_forcer(miner)
    wait_until(lambda: chain.tip() == (1, block_hash), 10, "block 1 on the chain")
    wait_until(lambda: pool.block(block_hash).get("result") == "accepted", 10, "the answer recorded")
    header = chain.call("getblockheader", block_hash)
    assert header["bits"] == BITS
    first = wait_until(lambda: test_chain(pool)["first_block"], 10, "block 1 named")
    assert first == {"hash": block_hash, "time": header["time"]}
    miner.client.close()


def test_a_node_at_other_bits_or_none_is_quarantined(pool_factory, fixed_node, regtest_cluster, miner_username):
    for node, config, chain in (
        (fixed_node, OTHER_BITS, BITS),
        # A stock node: regtest's own bits.
        (regtest_cluster, BITS, "207fffff"),
    ):
        pool = pool_factory(node=node, overrides={"test_chain": {"bits": config}})
        client = Sv1Client(pool.solo_v1_port)
        client.subscribe()
        assert client.authorize(miner_username) is True
        line = f"node is on chain regtest with bits {chain}, but the config names regtest with bits {config}"
        wait_until(lambda: line in pool.logs(), 10, "the wrong-chain log line")
        status, body = health(pool)
        assert (status, body["checks"]["node"], body["checks"]["work"]) == (503, "wrong_chain", False), body
        assert client.alive()
        assert not any(m.get("method") == "mining.notify" for m in client.notifications)
        client.close()


def first_difficulty(client):
    """The difficulty set before the first job."""
    difficulty = None
    while True:
        message = client.next_message()
        if message.get("method") == "mining.set_difficulty":
            difficulty = message["params"][0]
        elif message.get("method") == "mining.notify":
            return difficulty


def test_share_difficulty_is_clamped_to_the_chain_and_fixed_d_holds_it(pool_factory, fixed_node, miner_username):
    # The base config's ceiling, 1,000,000, is far above the chain's difficulty.
    pool = pool_factory(node=fixed_node, overrides=TEST_CHAIN)
    assert pool.config["vardiff"]["ceiling"] > DIFFICULTY
    client = Sv1Client(pool.solo_v1_port)
    client.subscribe()
    client.authorize(miner_username, "d=1")
    assert first_difficulty(client) == DIFFICULTY
    client.close()

    held = DIFFICULTY / 4
    miner = Sv1Miner(pool.solo_v1_port, miner_username, password=f"x,fixed-d={held}")
    assert miner.difficulty == held
    refused = miner.client.request("mining.suggest_difficulty", 1e-9)
    assert "fixed by fixed-d=" in refused["error"][1], refused
    assert miner.submit(miner.share()) is True
    miner.client.close()

    for password, reason in (
        ("fixed-d=1", "outside this pool's share difficulty range"),
        ("fixed-d=0", "not a positive number"),
        (f"d=1,fixed-d={held}", "not both"),
    ):
        client = Sv1Client(pool.solo_v1_port)
        client.subscribe()
        with pytest.raises(StratumError) as refusal:
            client.authorize(miner_username, password)
        assert refusal.value.code == UNAUTHORIZED and reason in refusal.value.message, (password, refusal.value)
        client.close()


def test_a_block_below_the_share_target_is_submitted(pool_factory, fixed_node, miner_username):
    """Without `[test_chain]` nothing clamps the share difficulty: a pool whose floor is above the chain's
    difficulty still submits a block that misses its share target, and counts it."""
    pinned = 16 * DIFFICULTY
    pool = pool_factory(node=fixed_node, overrides={"vardiff": {"floor": pinned, "ceiling": pinned}})
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    assert miner.difficulty == pinned
    assert miner.rejection(miner.share(meets=False)).code == LOW_DIFFICULTY, "no block, so refused"

    params, block_hash = miner.generator.block_below(miner.notify, miner.difficulty)
    assert miner.submit(params) is True
    wait_until(lambda: fixed_node.chain.tip()[1] == block_hash, 10, "the block on the chain")
    wait_until(lambda: pool.block(block_hash).get("result") == "accepted", 10, "the answer recorded")
    miner.client.close()


def test_mainnet_usernames_mine_and_look_up_as_their_regtest_form(
    pool_factory, fixed_node, regtest_cluster, solution_forcer
):
    address = regtest_cluster.miner_address(1)
    main = mainnet(address)
    username = f"{main}.rig"

    refusing = pool_factory(node=fixed_node, overrides=TEST_CHAIN)
    client = Sv1Client(refusing.solo_v1_port)
    client.subscribe()
    with pytest.raises(StratumError) as refusal:
        client.authorize(username)
    assert refusal.value.code == UNAUTHORIZED
    client.close()

    pool = pool_factory(node=fixed_node, overrides=overrides(test_chain={"mainnet_addresses": True}))
    pool.portal.forbid(main)
    miner = Sv1Miner(pool.solo_v1_port, username)
    _, block_hash = solution_forcer(miner)
    wait_until(lambda: pool.block(block_hash).get("result") == "accepted", 10, "the answer recorded")
    # The coinbase pays the address's script, which the node names in its regtest form.
    finder = coinbase(fixed_node, block_hash)["vout"][0]
    assert finder["scriptPubKey"]["address"] == address

    fleet = look_up(pool, username).json["fleet"]
    assert look_up(pool, f"{address}.rig").json == {"fleet": fleet}, "either form names one fleet"
    assert look_up(pool, f"{main.upper()}.rig").json == {"fleet": fleet}
    assert pool.portal.api(f"/api/v1/fleets/{fleet}").address == main, "a fleet page shows the mainnet form"

    # The stats list the fleet by its mainnet form, shortened; test_no_address_on_a_public_resource hides it.
    # A share on the block's own tip, for a best share this round.
    miner.clean_job()
    assert miner.submit(miner.share()) is True
    rows = wait_until(lambda: pool.portal.api("/api/v1/stats").json["best_shares"]["round"], 10, "a best share")
    assert [row["short_address"] for row in rows] == [listed(main)]
    miner.client.close()


def test_no_address_on_a_public_resource(pool_factory, fixed_node, regtest_cluster, solution_forcer):
    address = regtest_cluster.miner_address(2)
    main = mainnet(address)
    username = f"{main}.rig"
    pool = pool_factory(
        node=fixed_node,
        overrides=overrides(test_chain={"mainnet_addresses": True}, portal={"public_addresses": False},
                            telemetry={"rollup_secs": 2}),
    )
    pool.portal.forbid(*every_form(address), *every_form(main))
    # Held below the chain's difficulty, so that a share need not be a block. A find's hashrates count from its
    # run's second period, the first holding only part of one: a share starts the run, and once its period is
    # written, ten more before the find give its hashrates the fewest shares one is told from.
    miner = Sv1Miner(pool.solo_v1_port, username, password=f"x,fixed-d={DIFFICULTY / 4}")
    assert miner.submit(miner.share()) is True
    handle = last_handle(pool)
    wait_until(lambda: pool.rollups(handle), 10, "the run's first period written")
    for _ in range(10):
        assert miner.submit(miner.share()) is True
    _, block_hash = solution_forcer(miner)
    wait_until(lambda: pool.block(block_hash).get("result") == "accepted", 10, "the answer recorded")
    miner.clean_job()
    assert miner.submit(miner.share()) is True
    fleet = look_up(pool, username).json["fleet"]

    stats = wait_until(
        lambda: (s := pool.portal.api("/api/v1/stats").json)["best_shares"]["round"] and s["hash_rates"] and s,
        10,
        "the fleet listed",
    )
    for row in [*stats["best_shares"]["round"], *stats["best_shares"]["last_24h"], *stats["hash_rates"]]:
        assert row["short_address"] is None, row
    assert pool.portal.api("/api/v1/pool").json["public_addresses"] is False, "so a page labels the rows"
    detail = pool.portal.api(f"/api/v1/blocks/{block_hash}").json
    assert [o["role"] for o in detail["coinbase"]["outputs"]][0] == "finder"
    # The block names its finder by handle alone, and carries its figures at the find: its hash reached at least
    # the chain's fixed difficulty, and the hashrates fill once the rollups hold the find's period.
    assert detail["finder_short_address"] is None, detail
    assert detail["network_difficulty"] == detail["header"]["difficulty"], detail
    assert detail["hash_difficulty"] >= detail["network_difficulty"], detail
    detail = wait_until(
        lambda: (d := pool.portal.api(f"/api/v1/blocks/{block_hash}").json)["hash_rate"] is not None and d,
        10,
        "the block's hashrates",
    )
    assert 0 < detail["hash_rate"] <= detail["pool_hash_rate"], detail
    # Every public resource and page passes the scan, which now holds each form of both addresses.
    for path in (
        "/api/v1/pool", "/api/v1/stats", "/api/v1/blocks", f"/api/v1/blocks/{block_hash}",
        f"/api/v1/workers/{handle}", f"/api/v1/workers/{handle}/blocks",
    ):
        assert pool.portal.api(path).status == 200, path
    for path in ("/", "/stats.html", "/blocks.html", "/block.html", "/worker.html"):
        assert pool.portal.get(path).status == 200, path
    # The fleet's own resource shows its address, and only at its top level.
    assert pool.portal.api(f"/api/v1/fleets/{fleet}").address == main
    miner.client.close()


def counter(running, name, **labels):
    """A counter's value on `running` for the series with these labels, in the order the engine gives them; 0
    before any."""
    selector = ",".join(f'{key}="{value}"' for key, value in labels.items())
    match = re.search(rf"^{name}\{{{re.escape(selector)}\}} (\S+)$", running.metrics(), re.M)
    return float(match[1]) if match else 0.0


def test_admission_holds_each_address_and_the_pool(pool_factory, fixed_node, miner_username):
    pool = pool_factory(
        node=fixed_node, overrides=overrides(admission={"connections_per_ip": 2, "max_connections": 3})
    )

    def connect(source):
        client = Sv1Client(pool.solo_v1_port, source=source)
        return client, not client.closed_by_pool(timeout=1)

    a, admitted = connect("127.0.0.1")
    assert admitted
    b, admitted = connect("127.0.0.1")
    assert admitted
    c, admitted = connect("127.0.0.1")
    assert not admitted, "a third from one address"
    d, admitted = connect("127.0.0.2")
    assert admitted
    e, admitted = connect("127.0.0.3")
    assert not admitted, "a fourth in all"
    refused = "haysher_connections_refused_total"
    assert counter(pool, refused, pool="solo", transport="V1", reason="address") == 1
    assert counter(pool, refused, pool="solo", transport="V1", reason="pool") == 1
    for client in (a, c, e):
        client.close()
    # A connection closed frees its place.
    f = wait_until(lambda: (r := connect("127.0.0.3"))[1] and r[0], 10, "a place freed")
    f.subscribe()
    assert f.authorize(miner_username) is True
    for client in (b, d, f):
        client.close()


@pytest.mark.timeout(180)
def test_a_miner_over_max_hash_rate_is_sent_away_and_refused(pool_factory, fixed_node, miner_username):
    message = "Too fast for this pool: use the 10 TH/s one"
    pool = pool_factory(
        node=fixed_node,
        overrides=overrides(
            pools={"pooled": None, "hybrid": None},
            admission={"max_hash_rate": 100.0, "over_message": message, "refusal_secs": 3600},
        ),
    )
    # Each share counts DIFFICULTY / 2 × 2^32, about 2,000 hashes: one a second is about 20 times the limit.
    miner = Sv1Miner(pool.solo_v1_port, miner_username, password=f"fixed-d={DIFFICULTY / 2}", source="127.0.0.4")
    start = time.monotonic()
    sent_away = False
    while time.monotonic() - start < 90:
        try:
            miner.submit(miner.share())
        except (ConnectionClosed, OSError):
            sent_away = True
            break
        except StratumError:
            pass
        time.sleep(1)
    assert sent_away, "still connected after 90 s"
    assert time.monotonic() - start >= 60, "judged only once connected a minute"
    shown = [m for m in miner.client.notifications if m.get("method") == "client.show_message"]
    assert [m["params"] for m in shown] == [[message]], miner.client.notifications

    again = Sv1Client(pool.solo_v1_port, source="127.0.0.4")
    assert again.closed_by_pool(timeout=2), "its address is refused"
    assert counter(pool, "haysher_connections_sent_away_total", pool="solo", transport="V1") == 1
    assert counter(pool, "haysher_connections_refused_total", pool="solo", transport="V1", reason="sent_away") == 1
    other = Sv1Client(pool.solo_v1_port, source="127.0.0.5")
    assert not other.closed_by_pool(timeout=1), "another address is not"
    other.close()


@pytest.mark.timeout(180)
def test_a_v2_miner_over_max_hash_rate_is_sent_away_over_all_its_channels(pool_factory, fixed_node, miner_username):
    message = "Too fast for this pool: use the 10 TH/s one"
    pool = pool_factory(
        node=fixed_node,
        overrides=overrides(
            pools={"pooled": None, "hybrid": None},
            admission={"max_hash_rate": 100.0, "over_message": message, "refusal_secs": 3600},
        ),
    )
    # The chain's difficulty is every share's, so each is a block worth 2^-20 × 2^32 = 4,096 hashes: one a
    # second is about 40 times the limit, judged over the connection's two channels together.
    miner = Sv2Miner(pool, pool.solo_v2_port, miner_username, source="127.0.0.6")
    other = miner.client.open_extended(miner_username)
    assert other["event"] == "channel_opened", other
    start = time.monotonic()
    found = []
    while time.monotonic() - start < 90:
        try:
            submitted = miner.submit(kind="block")
            if not submitted["errors"]:
                found += submitted["hashes"]
            miner.next_job(timeout=5)
        except Sv2Error:
            break
        time.sleep(1)
    else:
        pytest.fail("still connected after 90 s")
    assert time.monotonic() - start >= 60, "judged only once connected a minute"
    assert miner.client.closed_by_pool(timeout=5)
    closes = [m for m in miner.client.messages() if m["message"] == "CloseChannel"]
    assert sorted(m["channel_id"] for m in closes) == [miner.channel_id, other["channel_id"]], closes
    assert {m["reason_code"] for m in closes} == {message}
    # The share that went over was credited and acknowledged: its block is on the chain.
    wait_until(lambda: pool.block(found[-1]).get("result") == "accepted", 10, "the last block accepted")

    # Its address is refused on either listener; another is not.
    again = Sv2Client()
    with pytest.raises(Sv2Error):
        again.connect(pool.solo_v2_port, pin=pool.authority_key(), source="127.0.0.6")
        again.setup()
    again.close()
    v1 = Sv1Client(pool.solo_v1_port, source="127.0.0.6")
    assert v1.closed_by_pool(timeout=2)
    v1.close()
    assert counter(pool, "haysher_connections_sent_away_total", pool="solo", transport="V2-native") == 1
    elsewhere = Sv2Miner(pool, pool.solo_v2_port, miner_username, source="127.0.0.7")
    elsewhere.close()


def test_retention_removes_a_quiet_fleet_and_its_block_reads_as_expired(
    pool_factory, fixed_node, regtest_cluster, solution_forcer
):
    username = f"{regtest_cluster.miner_address(3)}.rig"
    pool = pool_factory(
        node=fixed_node,
        overrides=overrides(
            # A pool that pays only its finders: no pool output, no fee.
            pools={"pooled": None, "hybrid": None},
            fees=None,
            telemetry={"rollup_secs": 1},
            # Four seconds, as a fraction of a day.
            retention={"fleet_days": 4 / 86_400},
        ),
    )
    miner = Sv1Miner(pool.solo_v1_port, username)
    _, block_hash = solution_forcer(miner)
    wait_until(lambda: pool.block(block_hash).get("status") == "confirmed_immature", 10, "confirmed")
    handle = last_handle(pool)
    fleet = look_up(pool, username).json["fleet"]
    assert pool.portal.api(f"/api/v1/blocks/{block_hash}").status == 200

    # Kept while a worker is connected, however long ago its last share.
    time.sleep(6)
    assert pool.portal.api(f"/api/v1/blocks/{block_hash}").status == 200, "a connected fleet is kept"
    miner.client.close()

    expired = wait_until(
        lambda: (r := pool.portal.api(f"/api/v1/blocks/{block_hash}")).status == 410 and r, 15, "the record expired"
    )
    assert expired.json["error"] == "expired"
    assert block_hash not in pool.blocks()
    assert not (pool.data_dir / "blocks" / f"{block_hash}.hex").exists()
    assert block_hash not in [b["hash"] for b in pool.portal.api("/api/v1/blocks").json["blocks"]]
    assert look_up(pool, username).status == 404
    assert pool.portal.api(f"/api/v1/fleets/{fleet}").status == 404
    assert pool.portal.api(f"/api/v1/workers/{handle}").status == 404
    # A block the node lacks is still not found.
    assert pool.portal.api(f"/api/v1/blocks/{'0' * 64}").status == 404
    # The block stays in the chain, paying its finder.
    assert fixed_node.chain.call("getblockheader", block_hash)["confirmations"] >= 1

    # A worker that returns gets the same handle, with a fresh history.
    back = Sv1Miner(pool.solo_v1_port, username)
    assert last_handle(pool) == handle
    assert back.submit(back.share()) is True
    assert wait_until(lambda: look_up(pool, username).status == 200, 10, "found again")
    back.client.close()


def test_every_block_pays_the_fixed_subsidy_past_the_halving(pool_factory, fixed_node, regtest_cluster,
                                                            miner_username, solution_forcer):
    chain = fixed_node.chain
    # Past regtest's first halving, at height 150, where a stock node pays 25 BTC.
    height = chain.call("getblockcount")
    if height < 151:
        chain.mine(151 - height, regtest_cluster.address("operator"))
    pool = pool_factory(node=fixed_node, overrides=TEST_CHAIN)
    assert wait_until(lambda: test_chain(pool)["subsidy_sats"], 10, "the template read") == SUBSIDY

    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    _, block_hash = solution_forcer(miner)
    wait_until(lambda: pool.block(block_hash).get("result") == "accepted", 10, "the answer recorded")
    assert chain.call("getblockheader", block_hash)["height"] > 150
    paid = coinbase(fixed_node, block_hash)["vout"]
    payee = miner_username.split(".")[0]
    expected = pool.reward_outputs(SUBSIDY, payee)
    assert [(o["scriptPubKey"].get("address"), round(o["value"] * 100_000_000)) for o in paid if o["value"]] == \
        expected
    detail = pool.portal.api(f"/api/v1/blocks/{block_hash}").json
    assert sum(o["sats"] for o in detail["coinbase"]["outputs"]) == SUBSIDY
    miner.client.close()
