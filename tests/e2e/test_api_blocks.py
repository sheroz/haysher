"""The block lists (API reference section 2.8): `/api/v1/blocks`, a worker's, and a fleet's, newest first, in
raw values. Each status, the nulls each pool gives, `blocks_to_maturity` counting down as the chain advances,
`finder_name` on the fleet's list alone, and `?limit`. Unknown and malformed handles answer JSON 404. A block's
own resource, `/api/v1/blocks/{hash}`, adds the node's answer, confirmations, header, and coinbase by role. Every
response passes the privacy scan."""

import json
import re
import time

from clients.sv1 import Sv1Miner
from wait import wait_until

FIELDS = {
    "height", "found_at", "hash", "pool", "transport", "finder", "miner", "status", "finder_sats", "pool_sats",
    "allocated_sats", "blocks_to_maturity", "hash_rate", "hash_difficulty", "network_difficulty",
    "finder_short_address",
}


def listed(pool, path="/api/v1/blocks"):
    response = pool.portal.api(path)
    assert response.status == 200, (path, response.body)
    assert response.header("cache-control") == "no-cache"
    return response.json["blocks"]


def block(pool, block_hash, path="/api/v1/blocks"):
    return next((b for b in listed(pool, path) if b["hash"] == block_hash), None)


def logged_handle(pool, event):
    return re.findall(r"handle=([a-z2-7]{16})", "\n".join(l for l in pool.logs().splitlines() if event in l))[-1]


def test_a_solo_block_through_each_status(pool_factory, fresh_node, miner_username, solution_forcer):
    pool = pool_factory(node=fresh_node, overrides={"node": {"rpc_timeout_secs": 1.0}})
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    handle = logged_handle(pool, "V1 authorized")
    worker = f"/api/v1/workers/{handle}/blocks"
    # Frozen, the node cannot answer the submission, so the block holds at submitted.
    fresh_node.pause()
    try:
        _, block_hash = solution_forcer(miner)
        miner.client.close()
        wait_until(lambda: "block submission unanswered" in pool.logs(), 10, "the unanswered submission")
        found = block(pool, block_hash)
        assert found["status"] == "submitted" and found["blocks_to_maturity"] is None
        recorded = found["found_at"]
        assert type(recorded) is int
        [fleet] = [r["fleet"] for r in pool.rows("SELECT fleet FROM fleets WHERE handle = ?", handle)]
        fleet_blocks = f"/api/v1/fleets/{fleet}/blocks"
        detail_path = f"/api/v1/blocks/{block_hash}"
        assert block(pool, block_hash, worker)["found_at"] == recorded
        assert block(pool, block_hash, fleet_blocks)["found_at"] == recorded
        assert pool.portal.api(detail_path).json["found_at"] == recorded
    finally:
        fresh_node.unpause()

    # One confirmation of the 101 maturity takes, once the template builds on it.
    found = wait_until(
        lambda: (b := block(pool, block_hash)) and b["blocks_to_maturity"] == 100 and b, 30, "100 to go"
    )
    assert set(found) == FIELDS, "finder_name is the fleet list's alone"
    assert found["status"] == "confirmed_immature"
    assert (found["pool"], found["transport"], found["finder"]) == ("solo", "V1", handle)
    assert isinstance(found["height"], int) and found["finder_sats"] > 0
    assert found["pool_sats"] is None and found["allocated_sats"] is None, "a solo block has neither"
    assert block(pool, block_hash, worker) == found
    assert found["found_at"] == recorded == pool.block(block_hash)["found_at"]
    assert block(pool, block_hash, fleet_blocks)["found_at"] == recorded
    assert pool.portal.api(detail_path).json["found_at"] == recorded

    fresh_node.chain.mine(1, fresh_node.funder_address())
    wait_until(lambda: block(pool, block_hash)["blocks_to_maturity"] == 99, 10, "99 to go")
    fresh_node.chain.mine(99, fresh_node.funder_address())
    # The lifecycle status and portal template update independently. Wait for both in the same row.
    wait_until(
        lambda: (b := block(pool, block_hash))["status"] == "mature" and b["blocks_to_maturity"] == 0,
        30,
        "mature with zero blocks to go",
    )

    fresh_node.chain.call("invalidateblock", block_hash)
    try:
        wait_until(lambda: block(pool, block_hash)["status"] == "orphaned", 30, "orphaned")
        assert block(pool, block_hash)["blocks_to_maturity"] is None, "off the chain"
    finally:
        fresh_node.chain.call("reconsiderblock", block_hash)
    wait_until(lambda: block(pool, block_hash)["status"] == "mature", 30, "mature again")


def test_a_rejected_block(pool_factory, fresh_node, miner_username, solution_forcer):
    pool = pool_factory(node=fresh_node)
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    # Hours behind the ntime the miner will submit, so the node sees the block as too far in the future.
    fresh_node.chain.call("setmocktime", int(miner.notify[7], 16) - 3 * 3600)
    try:
        _, block_hash = solution_forcer(miner)
        wait_until(lambda: (b := block(pool, block_hash)) and b["status"] == "rejected", 10, "rejected")
    finally:
        fresh_node.chain.call("setmocktime", 0)
    miner.client.close()
    assert block(pool, block_hash)["blocks_to_maturity"] is None


def mined_on(pool, block_hash):
    """Waits until the pool's work builds on the block just found, so that the next miner's job does too. On the
    tip before it, that job would turn stale, or find a block of the same height, which no list can order."""
    height = wait_until(lambda: (b := pool.block(block_hash)).get("result") and b["height"], 10, "the block answered")
    wait_until(
        lambda: pool.portal.api("/api/v1/pool").json["chain"]["tip_height"] == height, 10, "work on the found block"
    )


def test_each_list_holds_its_own_and_only_the_fleets_names_finders(pool, regtest_cluster, solution_forcer):
    address = regtest_cluster.miner_address(0)
    named = Sv1Miner(pool.pooled_v1_port, f"{address}.rig")
    named_handle = logged_handle(pool, "V1 authorized")
    _, first = solution_forcer(named)
    named.client.close()
    mined_on(pool, first)
    bare = Sv1Miner(pool.pooled_v1_port, address)
    bare_handle = logged_handle(pool, "V1 authorized")
    _, second = solution_forcer(bare)
    bare.client.close()
    mined_on(pool, second)
    stranger = Sv1Miner(pool.solo_v1_port, f"{regtest_cluster.miner_address(1)}.rig")
    _, third = solution_forcer(stranger)
    stranger.client.close()
    wait_until(lambda: pool.block(third).get("result"), 10, "the third block answered")

    everything = [b["hash"] for b in listed(pool)]
    assert everything.index(third) < everything.index(second) < everything.index(first), "newest first"
    pooled = block(pool, first)
    assert pooled["finder_sats"] is None, "a pooled block has no finder output"
    assert pooled["pool_sats"] > 0
    wait_until(lambda: block(pool, first)["allocated_sats"], 10, "the window allocated")
    assert "finder_name" not in pooled

    assert [b["hash"] for b in listed(pool, f"/api/v1/workers/{named_handle}/blocks")] == [first]
    [fleet] = {r["fleet"] for r in pool.rows("SELECT fleet FROM fleets WHERE handle = ?", named_handle)}
    rows = listed(pool, f"/api/v1/fleets/{fleet}/blocks")
    assert [b["hash"] for b in rows] == [second, first], "the fleet's own, newest first"
    assert [(b["finder"], b["finder_name"]) for b in rows] == [(bare_handle, ""), (named_handle, "rig")]


def test_limit_and_unknown_handles(pool, regtest_cluster, miner_username, solution_forcer):
    for _ in range(2):
        # A connection a block, each on the tip the last one left.
        miner = Sv1Miner(pool.solo_v1_port, miner_username)
        handle = logged_handle(pool, "V1 authorized")
        _, block_hash = solution_forcer(miner)
        miner.client.close()
        wait_until(lambda: pool.block(block_hash).get("result"), 10, "the block answered")
    assert len(listed(pool, "/api/v1/blocks?limit=1")) == 1
    assert len(listed(pool, f"/api/v1/workers/{handle}/blocks?limit=200")) == 2
    for limit in ("0", "201", "abc", "-1", ""):
        response = pool.portal.api(f"/api/v1/blocks?limit={limit}")
        assert response.status == 400, limit
        assert response.json["error"] == "bad_request", limit
    for path in ("/api/v1/workers/aaaaaaaaaaaaaaaa/blocks", "/api/v1/workers/nope/blocks",
                 "/api/v1/fleets/aaaaaaaaaaaaaaaa/blocks", "/api/v1/fleets/NOPE/blocks"):
        response = pool.portal.api(path)
        assert response.status == 404, path
        assert response.json["error"] == "not_found", path


def test_a_blocks_own_resource(pool, regtest_cluster, miner_username):
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    # A valid job time one minute ahead makes the header clock distinct from the pool clock.
    header_time = int(time.time()) + 60
    notify = list(miner.notify)
    notify[7] = f"{header_time:08x}"
    params, block_hash = miner.generator.block(notify, miner.difficulty)
    assert miner.submit(params) is True
    miner.client.close()
    wait_until(lambda: (b := block(pool, block_hash)) and b["status"] == "confirmed_immature", 30, "confirmed")

    response = pool.portal.api(f"/api/v1/blocks/{block_hash}")
    assert response.status == 200, response.body
    assert response.header("cache-control") == "no-cache"
    detail = response.json
    # Its row, as the lists give it; its hashrate fills once the rollups hold the find, so between two reads.
    row = block(pool, block_hash)
    assert {k: detail[k] for k in FIELDS} == {**row, "hash_rate": detail["hash_rate"]}, "its row, as the lists give it"
    assert set(detail) == FIELDS | {
        "pool_hash_rate", "answer", "confirmations", "header", "coinbase",
    }
    keys = [key for key, _ in json.loads(response.body, object_pairs_hook=list)]
    assert keys.count("found_at") == 1
    assert detail["found_at"] == pool.block(block_hash)["found_at"] < header_time
    assert detail["header"]["time"] == header_time
    assert detail["network_difficulty"] == detail["header"]["difficulty"]
    assert detail["hash_difficulty"] >= detail["network_difficulty"]
    assert detail["answer"] == "accepted"
    assert detail["confirmations"] >= 1
    header = regtest_cluster.chain.call("getblockheader", block_hash)
    assert detail["header"]["bits"] == header["bits"]
    assert detail["header"]["previous_block_hash"] == header["previousblockhash"]
    assert (detail["header"]["time"], detail["header"]["nonce"]) == (header["time"], header["nonce"])
    roles = [o["role"] for o in detail["coinbase"]["outputs"]]
    assert roles[0] == "finder" and "commitment" in roles, roles
    assert detail["coinbase"]["outputs"][0]["sats"] == detail["finder_sats"]
    assert all("address" not in o and "script" not in o for o in detail["coinbase"]["outputs"])

    (pool.data_dir / "blocks" / f"{block_hash}.hex").unlink()
    missing = pool.portal.api(f"/api/v1/blocks/{block_hash}").json
    assert missing["header"] is None and missing["coinbase"] is None
    assert missing["found_at"] == detail["found_at"]

    for path in (f"/api/v1/blocks/{'0' * 64}", f"/api/v1/blocks/{block_hash.upper()}", "/api/v1/blocks/nope"):
        response = pool.portal.api(path)
        assert response.status == 404, path
        assert response.json["error"] == "not_found", path
