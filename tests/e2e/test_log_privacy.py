"""The log at its most verbose: no fleet password in any line, and no line a client wrote."""

import json

import pytest

from clients.sv1 import ConnectionClosed, Sv1Client
from clients.sv2 import Sv2Client
from wait import wait_until

SECRET = "S3cretFleet"
FORGED = "2026-01-01T00:00:00.000000Z ERROR haysher::pool: CRITICAL: forged"
# Each way of writing a username that holds the secret and is refused for it.
REFUSED = [f"+50#{SECRET}", f"+name#{SECRET}", f"#correct+{SECRET}", f"+{SECRET}"]


@pytest.fixture
def traced(pool_factory):
    return pool_factory(env={"RUST_LOG": "haysher=trace"})


def connect_v2(pool):
    client = Sv2Client()
    client.connect(pool.solo_v2_port, pin=pool.authority_key())
    return client


def test_no_line_holds_a_fleet_password_over_v1(traced, miner_username):
    username = f"{miner_username}#{SECRET}"
    client = Sv1Client(traced.solo_v1_port)
    client.subscribe()
    for suffix in REFUSED:
        response = client.request("mining.authorize", f"{miner_username}{suffix}", "x")
        assert response["error"][0] == 24, response
    assert client.request("mining.authorize", miner_username, f"fixed-d={SECRET}")["error"][0] == 24
    assert client.authorize(username) is True
    client.request("mining.submit", username, "no-such-job", "00" * 8, "00000000", "00000000")
    # A method the pool does not know, and one spelled with an escape, as JSON allows.
    client.request("mining.authorise", username, SECRET)
    escaped = json.dumps({"id": 99, "method": "mining.authorize", "params": [username, "x"]})
    client.sock.sendall(escaped.replace("authorize", "\\u0061uthorize").encode() + b"\n")
    while client.read().get("id") != 99:
        pass
    # Not a request at all, which closes the connection.
    client.send(username)
    with pytest.raises(ConnectionClosed):
        while True:
            client.read()

    wait_until(lambda: "malformed JSON" in traced.logs(), 5, "the close logged")
    logs = traced.logs()
    assert logs.count("V1 authorization refused") == len(REFUSED) + 1
    assert 'method="mining.submit"' in logs and "no-such-job" in logs, "the rest of a submit is traced"
    assert SECRET not in logs


def test_no_line_holds_a_fleet_password_over_v2(traced, miner_username):
    username = f"{miner_username}#{SECRET}"
    client = connect_v2(traced)
    client.setup()
    for suffix in REFUSED:
        reply = client.open_extended(f"{miner_username}{suffix}")
        assert reply == {"event": "channel_error", "error_code": "unknown-user"}
    assert client.open_extended(username)["event"] == "channel_opened"
    client.close()
    # An open before the setup closes the connection.
    early = connect_v2(traced)
    early.send("open_extended_channel", user=username, timeout=2)
    wait_until(lambda: "before SetupConnection" in traced.logs(), 10, "the close logged")
    early.close()

    logs = traced.logs()
    assert logs.count("V2 channel open refused") == len(REFUSED)
    assert SECRET not in logs


def test_a_client_cannot_write_a_line_of_its_own(traced, miner_username):
    v1 = Sv1Client(traced.solo_v1_port)
    v1.request("mining.subscribe", f"miner\n{FORGED}")
    v1.request(f"mining.unknown\n{FORGED}", f"x\n{FORGED}")
    for username, password in [
        (f"{miner_username}\n{FORGED}", "x"),
        (f"{miner_username}+50\n{FORGED}", "x"),
        (miner_username, f"fixed-d=1\n{FORGED}"),
    ]:
        assert v1.request("mining.authorize", username, password)["error"][0] == 24
    v1.close()

    v2 = connect_v2(traced)
    assert v2.setup(vendor=f"refused\n{FORGED}", min_version=9, max_version=9)["event"] == "setup_error"
    assert v2.setup(vendor=f"accepted\n{FORGED}")["event"] == "setup_success"
    v2.close()

    logs = traced.logs()
    assert "V2 SetupConnection refused" in logs and "V2 connection set up" in logs
    assert FORGED in logs, "the vendor is logged, escaped"
    assert not [line for line in logs.splitlines() if line.startswith("2026-01-01")]
