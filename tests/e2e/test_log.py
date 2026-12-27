"""The log's set-up: standard output or a file a day, the lines of an ordinary run, the errors that stop the
pool, and what a panic does."""

import re
import resource
import socket
import subprocess
import time

import pytest

from clients.sv1 import ConnectionClosed, Sv1Client, Sv1Miner
from clients.sv2 import Sv2Client, Sv2Miner
from wait import wait_until

# A line of the log: its time, level, and the rest.
LINE = re.compile(r"\d{4}-\d\d-\d\dT[\d:.]+Z +(ERROR|WARN|INFO|DEBUG|TRACE) \S")
DAILY = re.compile(r"haysher-\d{4}-\d\d-\d\d\.log")
# What an ordinary run on a lone regtest node warns of.
EXPECTED = ["node has no peers"]
# Between the harness floor and regtest's network difficulty, so a share need not be a block.
PINNED = {"vardiff": {"floor": 3e-10, "ceiling": 3e-10}}


def daily_log(pool, folder):
    """The text of the daily files in `folder`, oldest first: two where a run crosses midnight."""
    names = sorted(path.name for path in folder.iterdir())
    assert names and all(DAILY.fullmatch(name) for name in names), names
    return "".join((folder / name).read_text() for name in names)


def serve(pool):
    """Runs `haysher serve` on the pool's config, which must not start, to its end."""
    return subprocess.run(
        [pool.binary, "serve", "--config", pool.config_path], capture_output=True, text=True, timeout=30
    )


def test_an_ordinary_run_logs_no_warning(pool, miner_username, solution_forcer):
    v1 = Sv1Miner(pool.solo_v1_port, miner_username)
    _, block_hash = solution_forcer(v1)
    # The V2 miner opens on the new tip's job, so its share is not stale.
    v1.clean_job()
    v2 = Sv2Miner(pool, pool.solo_v2_port, miner_username)
    assert v2.submit()["errors"] == []
    wait_until(lambda: pool.block(block_hash), 10, "the block recorded")
    v1.client.close()
    v2.close()
    assert pool.stop() == 0

    lines = pool.logs().splitlines()
    assert [line for line in lines if not LINE.match(line)] == [], "one line an event, with no journal mark"
    faults = [line for line in lines if LINE.match(line)[1] in ("WARN", "ERROR")]
    assert [line for line in faults if not any(text in line for text in EXPECTED)] == []
    messages = ["starting", "config loaded", "store open", "ready", "shutting down"]
    found = [next(i for i, line in enumerate(lines) if message in line) for message in messages]
    assert found == sorted(found)


def test_the_log_goes_to_a_file_a_day(pool_factory, miner_username):
    pool = pool_factory(overrides={"log": {"output": "file", "keep": 3}})
    folder = pool.data_dir / "logs"
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    assert miner.submit(miner.share()) is True
    miner.client.close()
    assert pool.stop() == 0

    assert pool.log_path.read_text() == f"logging to {folder}, keeping the last 3 files\n"
    text = daily_log(pool, folder)
    assert all(LINE.match(line) for line in text.splitlines())
    for message in ["starting", "ready", "V1 authorized", "shutting down"]:
        assert message in text
    assert folder.stat().st_mode & 0o777 == 0o700
    assert all(path.stat().st_mode & 0o777 == 0o600 for path in folder.iterdir())
    pool.start()
    again = daily_log(pool, folder)
    assert again.startswith(text) and again.count(": ready") == 2, "a restart appends"


def test_a_log_folder_that_cannot_be_used_stops_the_start(pool_factory):
    pool = pool_factory()
    pool.kill()
    blocked = pool.data_dir / "blocked"
    blocked.write_text("a file")
    config = pool.config_path.read_text()
    pool.config_path.write_text(f'{config}\n[log]\noutput = "file"\ndir = "blocked"\n')
    ended = serve(pool)
    assert ended.returncode == 1
    assert ended.stdout == ""
    assert ended.stderr.startswith("error: ") and str(blocked) in ended.stderr


@pytest.mark.parametrize("output", ["stdout", "file"])
def test_what_stops_the_pool_is_logged_and_on_stderr(pool_factory, output):
    pool = pool_factory(overrides={"log": {"output": output}})
    pool.kill()
    # A Stratum port that another listener has: the portal opens last, so the metrics endpoint.
    config = pool.config_path.read_text()
    taken = f'"127.0.0.1:{pool.metrics_port}"'
    pool.config_path.write_text(config.replace(f'"127.0.0.1:{pool.solo_v1_port}"', taken))
    ended = serve(pool)
    assert ended.returncode == 1
    logged = ended.stdout if output == "stdout" else daily_log(pool, pool.data_dir / "logs")
    [stopped] = [line for line in logged.splitlines() if "the pool stopped" in line]
    assert LINE.match(stopped)[1] == "ERROR" and "cannot listen on" in stopped
    assert ended.stderr.startswith("error: cannot listen on")


def test_a_filter_that_does_not_parse_is_named_once_and_the_default_used(pool_factory):
    pool = pool_factory(env={"RUST_LOG": "haysher=loud"})
    [warning] = [line for line in pool.logs().splitlines() if "RUST_LOG" in line]
    assert " WARN " in warning and "info,zeromq=error" in warning
    assert " INFO " in pool.logs() and " DEBUG " not in pool.logs()


def test_a_command_logs_apart_from_its_result(pool, regtest_cluster):
    address = regtest_cluster.miner_address(0)
    issued = subprocess.run(
        [pool.binary, "token", "issue", address, "--config", pool.config_path],
        capture_output=True,
        text=True,
        env={"RUST_LOG": "loud=loud=loud"},
    )
    assert issued.returncode == 0
    assert issued.stdout.startswith("balance token for ") and "RUST_LOG" not in issued.stdout
    assert " WARN " in issued.stderr and "RUST_LOG" in issued.stderr


def panics(pool):
    """The log's lines of a panic: the hook's, apart from what Rust itself prints on standard error."""
    return [line for line in pool.logs().splitlines() if "a task panicked" in line]


def test_a_panic_in_a_session_ends_that_session_alone(pool_factory, miner_username):
    pool = pool_factory(overrides=PINNED, env={"HAYSHER_FAILPOINT": "session-panics"})
    miner = Sv1Miner(pool.solo_v1_port, miner_username)
    with pytest.raises((ConnectionClosed, OSError)):
        miner.submit(miner.share())
    [line] = panics(pool)
    assert LINE.match(line)[1] == "ERROR" and "CRITICAL" in line
    assert "src/stratum/v1/session.rs:" in line and "failpoint: session-panics" in line
    other = Sv1Miner(pool.solo_v1_port, miner_username)
    assert other.submit(other.share()) is True
    assert pool.stop() == 0


def test_a_panic_in_a_background_task_stops_the_pool(pool_factory, miner_username):
    pool = pool_factory(overrides=PINNED, env={"HAYSHER_FAILPOINT": "journal-panics"})
    miner = Sv1Miner(pool.pooled_v1_port, miner_username)
    miner.client.send({"id": 9, "method": "mining.submit", "params": [miner_username, *miner.share()]})
    wait_until(pool.exited, 10, "the pool to stop")
    assert pool.process.returncode == 1
    assert len(panics(pool)) == 1
    assert "a background task panicked: share journal" in pool.logs()
    assert pool.journal() == []
    pool.env = {}
    pool.start()


def lines(pool, text, level="INFO"):
    return [line for line in pool.logs().splitlines() if text in line and f" {level} " in line]


def test_a_warning_says_whose_connection_it_is_where_warnings_alone_are_logged(pool_factory):
    pool = pool_factory(env={"RUST_LOG": "warn"})
    client = Sv1Client(pool.solo_v1_port)
    client.subscribe()
    assert client.request("mining.authorize", "nobody", "x")["error"]
    [refused] = lines(pool, "V1 authorization refused", "WARN")
    assert f"miner{{peer=127.0.0.1:{client.sock.getsockname()[1]} pool=solo transport=V1}}" in refused


def test_every_line_of_a_connection_says_whose_it_is(pool_factory, miner_username):
    pool = pool_factory(overrides=PINNED, env={"RUST_LOG": "haysher=debug"})
    v1 = Sv1Miner(pool.solo_v1_port, miner_username)
    share = v1.share()
    assert v1.submit(share) is True
    v1.rejection(share)
    assert v1.client.request("mining.authorize", "nobody", "x")["error"]
    port = v1.client.sock.getsockname()[1]
    v1.client.close()
    v2 = Sv2Miner(pool, pool.solo_v2_port, miner_username)
    assert v2.submit()["errors"] == []
    assert v2.submit(kind="duplicate")["errors"]
    v2.close()
    wait_until(lambda: lines(pool, "V2 disconnected"), 10, "the V2 disconnect")

    sessions = {}
    for line in pool.logs().splitlines():
        if re.search(r"stratum::v[12]::(session|channel): ", line):
            [(peer, transport)] = re.findall(r"miner\{peer=(\S+) pool=solo transport=(\S+)\}: haysher::stratum", line)
            assert [line.count(f"{field}=") for field in ("peer", "pool", "transport")] == [1, 1, 1], line
            sessions.setdefault((peer, transport), []).append(line)
    texts = {
        "V1": ["connection", "authorized", "job", "share accepted", "share rejected", "authorization refused"],
        "V2-native": ["connection", "connection set up", "channel opened", "job", "share accepted", "share rejected"],
    }
    assert sorted(transport for _, transport in sessions) == sorted(texts), "one connection each"
    for (_, transport), found in sessions.items():
        for text in texts[transport]:
            assert any(f": {transport[:2]} {text}" in line for line in found), text
    assert (f"127.0.0.1:{port}", "V1") in sessions
    [handle] = re.findall(r"V1 authorized.* handle=(\w+)", pool.logs())
    [left] = lines(pool, "V1 disconnected")
    assert f"handle={handle} reason=" in left
    [left] = lines(pool, "V2 disconnected")
    assert "channels=1 reason=" in left


def test_one_v1_connection_logs_a_bounded_number_of_authorizations(pool_factory, miner_username):
    pool = pool_factory(env={"RUST_LOG": "haysher=debug"})
    client = Sv1Client(pool.solo_v1_port)
    client.subscribe()
    for i in range(100):
        assert client.request("mining.authorize", f"{miner_username}{i}", "x")["result"] is True
    assert len(lines(pool, "V1 authorized")) == 16
    assert len(lines(pool, "V1 authorized", "DEBUG")) == 84
    assert len(lines(pool, "further V1 authorizations are logged at debug")) == 1
    # Another connection has its own.
    Sv1Miner(pool.solo_v1_port, miner_username)
    assert len(lines(pool, "V1 authorized")) == 17


def test_one_v2_connection_logs_a_bounded_number_of_channels(pool_factory, miner_username):
    pool = pool_factory(env={"RUST_LOG": "haysher=debug"})
    client = Sv2Client()
    client.connect(pool.solo_v2_port, pin=pool.authority_key())
    client.setup()
    for i in range(1, 101):
        opened = client.open_extended(miner_username)
        assert opened["channel_id"] == i
        # CloseChannel: the channel's id and an empty reason, with the bit that marks a channel's message.
        client.command("raw_frame", msg_type=0x18, ext_type=0x8000, payload=i.to_bytes(4, "little").hex() + "00")
    wait_until(lambda: len(lines(pool, "V2 channel closed", "DEBUG")) == 36, 10, "the closes logged")
    for text in ["V2 channel opened", "V2 channel closed"]:
        assert len(lines(pool, text)) == 64
        assert len(lines(pool, text, "DEBUG")) == 36
    assert len(lines(pool, "further V2 channels are logged at debug")) == 1
    client.close()


def test_a_connection_refused_at_setup_again_and_again_is_closed(pool):
    client = Sv2Client()
    client.connect(pool.solo_v2_port, pin=pool.authority_key())
    for _ in range(16):
        assert client.setup(min_version=9, max_version=9)["event"] == "setup_error"
    client.send("setup", min_version=9, max_version=9)
    wait_until(lambda: "too many refused SetupConnection" in pool.logs(), 10, "the close")
    assert len(lines(pool, "V2 SetupConnection refused", "WARN")) == 17
    client.close()


def test_a_listener_out_of_descriptors_is_logged_at_its_start_and_end(pool, miner_username):
    Sv1Miner(pool.solo_v1_port, miner_username)
    pid = pool.process.pid
    limits = resource.prlimit(pid, resource.RLIMIT_NOFILE)
    # Below what the pool has open, so it can open nothing more; what it has open works on.
    resource.prlimit(pid, resource.RLIMIT_NOFILE, (3, limits[1]))
    waiting = [socket.create_connection(("127.0.0.1", port)) for port in (pool.solo_v1_port, pool.solo_v2_port)]
    failure = "cannot accept connections"
    wait_until(lambda: len(lines(pool, failure, "ERROR")) == 2, 10, "both listeners' failures")
    time.sleep(1)
    resource.prlimit(pid, resource.RLIMIT_NOFILE, limits)
    wait_until(lambda: len(lines(pool, "accepting connections again")) == 2, 10, "both listeners' recovery")
    failed = lines(pool, failure, "ERROR")
    assert len(failed) == 2, "one line for each, over a second of retries"
    for line, transport, port in zip(sorted(failed, key=lambda l: "V2" in l), ["V1", "V2-native"], [pool.solo_v1_port, pool.solo_v2_port]):
        assert "pool=solo" in line and f"transport={transport} " in line and f"127.0.0.1:{port}" in line
    for connection in waiting:
        connection.close()
    Sv1Miner(pool.solo_v1_port, miner_username)
