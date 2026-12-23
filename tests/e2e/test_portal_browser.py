"""The portal's pages in a browser: headless Chrome, driven
through Playwright on the host's own install, opens the pages the binary serves against a regtest pool. The
lookup opens a fleet with no username, address, worker name, or password in any URL, and shows its refusals;
the fleet selector keeps the saved order, and the fleet page alone lists the saved fleets; the fleet and worker
pages fill, take live events, and draw their charts, the 10-minute hashrate marked while it measures and fills; the fleet page adds a fleet by its own lookup, and the overview's lookup follows its intro
whether or not a fleet is saved, a site's own card after it; the setup cards give each URL's host and port apart, and a site may replace
them, keeping a key card only for a coming key; the worker
page links back to a fleet this browser saved, and opened elsewhere shows no address, name, or fleet; the overview, stats, blocks, and balance pages fill. A page holds the words of a state only while it
applies: the health notice warns of an outage and says when the status is unknown, a solo pool shows no Balance
link and no Payouts card, and the overview says the pool's details are unavailable without hiding its intro or lookup. No
page logs a console error, an uncaught error, or a CSP violation, and no request fails but those a page
expects."""

import re
from datetime import UTC, datetime
from urllib.parse import urlparse

import pytest
from playwright.sync_api import Error, expect, sync_playwright

from clients.http import listed, short
from clients.sv1 import Sv1Miner
from clients.sv2 import Sv2Miner
from payouts import start
from test_authority_rotation import SWITCH, make_next_key
from wait import wait_until

PHONE = {"width": 390, "height": 844}
# A fleet password: 8 characters or more.
PASSWORD = "garage-pass-1"
SECOND_PASSWORD = "shed-pass-22"
# How long a page may take to show what the pool sends, its live events included.
SHOWN_MS = 10_000
# A pool without [group] answers its group resources 404: the stats page reads them to show the pool's own
# figures, and the blocks page to read the pool's own blocks.
NO_GROUP = (404, "/api/v1/group")
NO_GROUP_BLOCKS = (404, "/api/v1/group/blocks")
NO_GROUP_STATS = (404, "/api/v1/group/stats")
# The health check while miners get no work.
NO_WORK = (503, "/api/v1/health")
# How often common.js reads the health check.
HEALTH_EVERY_MS = 30_000
# A pool of the regtest config with its solo pool alone: no PPLNS window, so no payout terms.
SOLO_ONLY = {"pools": {"pooled": None, "hybrid": None}}
FAST_TIMEOUTS = {"node": {"rpc_timeout_secs": 1.0, "longpoll_timeout_secs": 2.0}}
# Words a page shows only in a state that may not apply: an outage, a failed read, payout terms. A healthy solo
# pool's pages hold none of them, hidden elements included.
STATE_PHRASES = (
    "cannot reach", "cannot be reached", "no new work", "temporarily unavailable", "cannot be read",
    "Payouts are", "not enabled", "balances accrue", "testing",
)
# Chrome drops the requests still waiting for a connection, a page's scripts among them, whenever an interface
# of the host comes or goes, as for each Docker container that starts or stops. No switch turns that off. A test
# that fails after it runs again, on a pool of its own; any other failure stands.
NETWORK_CHANGED = "net::ERR_NETWORK_CHANGED"
pytestmark = pytest.mark.flaky(reruns=2, condition=lambda: Session.network_changed)


@pytest.fixture(autouse=True)
def network_unchanged():
    Session.network_changed = False


@pytest.fixture(scope="session")
def browser():
    """One headless Chrome per test process: the host's own, so nothing downloads a browser."""
    with sync_playwright() as playwright:
        try:
            chrome = playwright.chromium.launch(channel="chrome")
        except Error as e:
            pytest.fail(f"the browser suite needs Google Chrome on the test host: {e}")
        yield chrome
        chrome.close()


class Session:
    """A fresh browser context on one pool, as a new visitor's: every request's URL, and every console error,
    uncaught error, and failed response, which `check` asserts on at the end of a test."""

    # Whether Chrome dropped a request of the running test for NETWORK_CHANGED.
    network_changed = False

    def __init__(self, browser, pool, **options):
        self.base = f"http://127.0.0.1:{pool.portal_port}"
        self.context = browser.new_context(viewport=PHONE, **options)
        self.urls, self.errors, self.failed = [], [], []
        self.context.on("request", lambda request: self.urls.append(request.url))
        self.context.on(
            "response",
            lambda response: response.status >= 400
            and self.failed.append((response.status, urlparse(response.url).path)),
        )
        self.context.on("requestfailed", self._request_failed)

    def _request_failed(self, request):
        if request.failure == NETWORK_CHANGED:
            Session.network_changed = True

    def open(self, path, clock=False):
        """The page at `path`; with `clock`, its timers run only as the test moves its clock on."""
        page = self.context.new_page()
        if clock:
            page.clock.install()
        # A failed response is logged as "Failed to load resource"; `failed` holds it, with its path.
        page.on(
            "console",
            lambda message: message.type == "error"
            and not message.text.startswith("Failed to load resource")
            and self.errors.append(message.text),
        )
        page.on("pageerror", lambda error: self.errors.append(str(error)))
        page.goto(self.base + path)
        return page

    def check(self, *expected):
        assert not self.errors, self.errors
        assert not [failed for failed in self.failed if failed not in expected], self.failed

    def close(self):
        self.context.close()


@pytest.fixture
def session(browser):
    sessions = []

    def open_session(pool, **options):
        sessions.append(Session(browser, pool, **options))
        return sessions[-1]

    yield open_session
    for each in sessions:
        each.close()


def ready(page):
    # Shown, not visible: a site that empties the overview's cards leaves its ready part with nothing to show.
    expect(page.locator("[data-state=ready]:not([hidden])").first).to_be_attached(timeout=SHOWN_MS)


def open_fleet_removal(page):
    page.click("#fleet-more-open")
    page.click("#forget")


def notice(page):
    """What the health notice shows: nothing while miners get work."""
    return page.locator("#health-notice > :not(template)")


def text(page):
    """The page's text, hidden elements included; a <template>'s content is not the page's."""
    return page.evaluate("document.body.textContent")


def handles(pool, event):
    return re.findall(r"handle=([a-z2-7]{16})", "\n".join(l for l in pool.logs().splitlines() if event in l))


def measuring(card):
    """Before its 10th share, the 10-minute hashrate shows a dash, marked as measuring by a note whose pulse
    keeps in step when the card is rebuilt. Neither the 1-minute nor the 1-hour hashrate is shown."""
    expect(card.locator("[data-bind='hash_rate.10m']")).to_have_text("–")
    note = card.locator(".readings .filling")
    expect(note).to_have_text(re.compile(r"^measuring · \d of 10 shares$"), timeout=SHOWN_MS)
    assert note.evaluate("e => e.getAnimations()[0].startTime") == 0
    expect(card.page.locator("[data-bind='hash_rate.1m'], [data-bind='hash_rate.1h']")).to_have_count(0)


def lookup(pool, username, password=""):
    body = {"username": username, "password": password}
    found = wait_until(
        lambda: (r := pool.portal.api("/api/v1/lookup", method="POST", body=body)).status == 200 and r,
        10,
        f"a fleet for {username}",
    )
    return found.json["fleet"]


def test_the_lookup_opens_the_fleet_with_no_username_in_any_url(pool, regtest_cluster, session):
    address = regtest_cluster.miner_address(0)
    pool.portal.secrets.append(PASSWORD)
    pool.portal.secrets.append(SECOND_PASSWORD)
    kitchen = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    garage = Sv1Miner(pool.solo_v1_port, f"{address}.garage", password=PASSWORD)
    for miner in (kitchen, garage):
        assert miner.submit(miner.share()) is True
    open_fleet, private_fleet = lookup(pool, f"{address}.kitchen"), lookup(pool, f"{address}.garage", PASSWORD)
    assert open_fleet != private_fleet
    browsing = session(pool)
    page = browsing.open("/")
    for username, password, fleet, device in [
        (f"{address}.kitchen", "", open_fleet, "kitchen"),
        (f"{address}.garage", PASSWORD, private_fleet, "garage"),
    ]:
        page.goto(browsing.base + "/")
        page.fill("input[name=username]", username)
        page.fill("input[name=password]", password)
        page.click("#lookup-form button")
        page.wait_for_url(f"**/fleet.html#{fleet}", timeout=SHOWN_MS)
        ready(page)
        expect(page.locator("#live")).to_contain_text(device, timeout=SHOWN_MS)
        expect(page.locator("#fleet-title")).to_have_text("My fleet", use_inner_text=True)
    # The switcher keeps the saved order across visits and repeated lookups.
    open_tab = f"{address[:6]}…{address[-4:]}"
    private_tab = f"{open_tab} · private"
    order = [private_tab, open_tab]
    switch = page.locator("#fleets select")
    options = switch.locator("option")
    expect(options).to_have_text(order)
    expect(switch).to_have_value(private_fleet)
    expect(page.locator("#address")).to_be_hidden()
    expect(page.locator("#fleets a")).to_have_text("← All fleets")
    more = page.get_by_role("button", name="More fleet actions")
    popover = page.locator("#fleet-more-actions")
    more.press("Enter")
    expect(popover).to_be_visible()
    more.press("Tab")
    expect(page.locator("#show-address")).to_be_focused()
    page.keyboard.press("Escape")
    expect(popover).to_be_hidden()
    expect(more).to_be_focused()
    more.click()
    page.locator("#fleet-title").click()
    expect(popover).to_be_hidden()
    # Some touch browsers blur the trigger before the click without focusing the menu button.
    page.evaluate("""() => {
        for (const id of ["show-address", "copy-address"]) {
            document.getElementById(id).addEventListener("mousedown", event => {
                event.preventDefault();
                document.getElementById("fleet-more-open").blur();
            }, {once: true});
        }
    }""")
    more.click()
    page.click("#show-address")
    full_address = page.locator("#fleet-address code")
    expect(full_address).to_have_text(address)
    expect(full_address).to_be_focused()
    page.click("#hide-address")
    expect(full_address).to_be_hidden()
    expect(more).to_be_focused()
    page.evaluate("""() => {
        Object.defineProperty(navigator.clipboard, "writeText", {value: () => Promise.reject()});
        document.execCommand = () => false;
    }""")
    more.click()
    page.click("#copy-address")
    expect(full_address).to_be_visible()
    expect(page.locator("#address-status")).to_have_text("Address selected for copying.")
    assert page.evaluate("getSelection().toString()") == address
    page.click("#hide-address")
    switch.select_option(open_fleet)
    page.wait_for_url(f"**/fleet.html#{open_fleet}", timeout=SHOWN_MS)
    ready(page)
    expect(switch).to_have_value(open_fleet)
    expect(options).to_have_text(order)
    page.goto(browsing.base + "/")
    page.fill("input[name=username]", f"{address}.kitchen")
    page.click("#lookup-form button")
    page.wait_for_url(f"**/fleet.html#{open_fleet}", timeout=SHOWN_MS)
    ready(page)
    expect(options).to_have_text(order)

    # The fleet page alone lists the saved fleets in that order, each linking to its fleet:
    # a worker online each, connected under 10 minutes, so with no hashrate yet.
    page.goto(browsing.base + "/fleet.html")
    summary = page.locator("[data-state=fleets]")
    expect(summary.locator("h1")).to_have_text("My fleets", timeout=SHOWN_MS)
    expect(page.locator("#fleets")).to_be_hidden()
    rows = summary.locator("tbody tr")
    expect(rows).to_have_count(2)
    for row, fleet, tab in [(rows.nth(0), private_fleet, private_tab), (rows.nth(1), open_fleet, open_tab)]:
        expect(row.locator("a")).to_have_text(tab)
        expect(row.locator("a")).to_have_attribute("href", f"/fleet.html#{fleet}")
        expect(row.locator("td").nth(1)).to_have_text("1 of 1 online", timeout=SHOWN_MS)
        expect(row.locator("td").nth(2).locator("span")).to_have_text("–")
        expect(row).not_to_have_class(re.compile("offline"))
    # A fleet with no worker online is greyed.
    kitchen.client.close()
    wait_until(
        lambda: pool.portal.api(f"/api/v1/fleets/{open_fleet}").json["pools"][0]["online"] == 0,
        10,
        "the open fleet's worker offline",
    )
    page.reload()
    expect(rows.nth(1).locator("td").nth(1)).to_have_text("0 of 1 online", timeout=SHOWN_MS)
    expect(rows.nth(1)).to_have_class(re.compile("offline"))
    expect(rows.nth(0)).not_to_have_class(re.compile("offline"))

    # A fleet saved with "Save to my fleets" goes first. Removal can be cancelled or undone.
    Sv1Miner(pool.solo_v1_port, f"{address}.shed", password=SECOND_PASSWORD)
    third = lookup(pool, f"{address}.shed", SECOND_PASSWORD)
    page.goto(browsing.base + f"/fleet.html#{third}")
    ready(page)
    page.click("#save")
    distinct_order = [f"{private_tab} · {third[-4:]}", f"{private_tab} · {private_fleet[-4:]}", open_tab]
    expect(options).to_have_text(distinct_order)
    expect(switch).to_have_value(third)
    open_fleet_removal(page)
    page.click("#cancel")
    expect(more).to_be_focused()
    open_fleet_removal(page)
    page.click("#remove")
    expect(page.locator("#save")).to_be_visible()
    page.click("#undo")
    expect(options).to_have_text(distinct_order)
    expect(more).to_be_focused()
    open_fleet_removal(page)
    page.click("#remove")
    page.click("#fleets a")
    expect(summary.locator("h1")).to_be_visible(timeout=SHOWN_MS)
    expect(rows).to_have_count(2)
    expect(rows.nth(0).locator("a")).to_have_attribute("href", f"/fleet.html#{private_fleet}")
    rows.nth(0).locator("a").click()
    ready(page)
    open_fleet_removal(page)
    page.click("#remove")
    page.goto(browsing.base + "/fleet.html")
    page.wait_for_url(f"**/fleet.html#{open_fleet}", timeout=SHOWN_MS)
    ready(page)
    expect(page.locator("#fleet-title")).to_have_text("My fleet", use_inner_text=True)
    expect(page.locator("#fleets")).to_be_hidden()
    expect(page.locator("#address")).to_be_visible()
    page.click("#address")
    expect(full_address).to_be_visible()
    expect(full_address).to_have_text(address)
    page.goto(browsing.base + "/")
    for username, refusal in [(address, "worker_name_required"), (f"{address}.nobody", "not_found")]:
        page.fill("input[name=username]", username)
        page.fill("input[name=password]", "")
        page.click("#lookup-form button")
        expect(page.locator(f"#lookup-answer [data-if={refusal}]")).to_be_visible(timeout=SHOWN_MS)
    for url in browsing.urls:
        for secret in (address.lower(), "kitchen", "garage", "shed", "nobody", PASSWORD, SECOND_PASSWORD):
            assert secret not in url.lower(), url
    browsing.check((400, "/api/v1/lookup"), (404, "/api/v1/lookup"))


def test_the_fleet_page_adds_a_fleet_by_its_own_lookup(pool, regtest_cluster, session):
    address = regtest_cluster.miner_address(0)
    pool.portal.secrets.append(PASSWORD)
    kitchen = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    garage = Sv1Miner(pool.solo_v1_port, f"{address}.garage", password=PASSWORD)
    for miner in (kitchen, garage):
        assert miner.submit(miner.share()) is True
    open_fleet, private_fleet = lookup(pool, f"{address}.kitchen"), lookup(pool, f"{address}.garage", PASSWORD)
    browsing = session(pool)
    # With no fleet saved, the fleet page has the lookup itself.
    page = browsing.open("/fleet.html")
    adder = page.locator("#add-fleet")
    expect(page.locator("[data-state=none] h1")).to_have_text("My fleet", timeout=SHOWN_MS)
    expect(adder).to_be_visible()
    adder.locator("input[name=username]").fill(f"{address}.kitchen")
    adder.locator("button[type=submit]").click()
    page.wait_for_url(f"**/fleet.html#{open_fleet}", timeout=SHOWN_MS)
    ready(page)
    # On a saved fleet, "Add a fleet" opens it under the fleet's head, ready for a username.
    expect(adder).to_be_hidden()
    page.click("#add-fleet-open")
    expect(page.locator("#fleet-head + #add-fleet")).to_be_visible()
    expect(adder.locator("input[name=username]")).to_be_focused()
    adder.locator("input[name=username]").fill(f"{address}.garage")
    adder.locator("input[name=password]").fill(PASSWORD)
    adder.locator("button[type=submit]").click()
    page.wait_for_url(f"**/fleet.html#{private_fleet}", timeout=SHOWN_MS)
    ready(page)
    expect(page.locator("#fleets option")).to_have_count(2)
    # Looking up the fleet the page shows loads it again.
    page.click("#add-fleet-open")
    adder.locator("input[name=username]").fill(f"{address}.garage")
    adder.locator("input[name=password]").fill(PASSWORD)
    with page.expect_navigation(timeout=SHOWN_MS):
        adder.locator("button[type=submit]").click()
    ready(page)
    # With two saved, the summary opens the lookup in place, and a refusal answers there.
    page.goto(browsing.base + "/fleet.html")
    expect(page.locator("[data-state=fleets] tbody tr")).to_have_count(2, timeout=SHOWN_MS)
    page.click("#add-from-list")
    expect(adder).to_be_visible()
    adder.locator("input[name=password]").fill(PASSWORD)
    page.click("#close-lookup")
    expect(page.locator("#add-from-list")).to_be_focused()
    page.click("#add-from-list")
    expect(adder.locator("input[name=password]")).to_have_value("")
    adder.locator("input[name=username]").fill(f"{address}.nobody")
    adder.locator("button[type=submit]").click()
    expect(adder.locator("#lookup-answer [data-if=not_found]")).to_be_visible(timeout=SHOWN_MS)
    # A link to a fleet the pool does not know has it too.
    unknown = "a" * 16
    page.goto(browsing.base + f"/fleet.html#{unknown}")
    expect(page.locator("[data-state=not-found] h1")).to_be_visible(timeout=SHOWN_MS)
    expect(adder).to_be_visible()
    # With a fleet saved, the overview's lookup still follows the intro.
    page.goto(browsing.base + "/")
    ready(page)
    expect(page.locator("main > h1 + #lookup")).to_have_count(1)
    for url in browsing.urls:
        for secret in (address.lower(), "kitchen", "garage", "nobody", PASSWORD):
            assert secret not in url.lower(), url
    browsing.check((404, "/api/v1/lookup"), (404, f"/api/v1/fleets/{unknown}"))


def test_the_fleet_page_fills_takes_live_events_and_draws_its_chart(pool_factory, regtest_cluster, session):
    # Exercise a real completed chart bucket within the browser timeout.
    pool = pool_factory(overrides={"telemetry": {"rollup_secs": 2}})
    address = regtest_cluster.miner_address(0)
    miner = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    # A second device on the same username shares its row, which says so; kept open for the test.
    sharing = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    Sv2Miner(pool, pool.solo_v2_port, f"{address}.shed")
    assert miner.submit(miner.share()) is True
    fleet = lookup(pool, f"{address}.kitchen")
    browsing = session(pool)
    page = browsing.open(f"/fleet.html#{fleet}")
    ready(page)
    # Opened from a link, the fleet is shown and not saved until asked.
    expect(page.locator("#fleet-title")).to_have_text("Fleet", use_inner_text=True)
    expect(page.locator("#my-fleet")).to_be_hidden()
    expect(page.locator("#forget")).to_be_hidden()
    expect(page.locator("#fleet-head code")).to_have_text(short(address))
    expect(page.locator("#live article h2").first).to_have_text("Solo")
    for device in ("kitchen", "shed"):
        expect(page.locator("#live tbody[data-each=devices]")).to_contain_text(device)
    accepted = page.locator("#live article [data-bind=accepted]").first
    expect(accepted).to_have_text("1", timeout=SHOWN_MS)
    assert miner.submit(miner.share()) is True
    expect(accepted).to_have_text("2", timeout=SHOWN_MS)
    measuring(page.locator("#live article").first)
    expect(page.locator("#workers tbody[data-each=devices] .filling").first).to_contain_text("measuring")
    expect(page.locator("#chart canvas").first).to_be_visible(timeout=SHOWN_MS)
    expect(page.locator("#chart button[data-range='30d']")).to_have_text("30 d")
    zone = page.evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone")
    expect(page.locator("#chart-zone")).to_have_text(f"Local time ({zone})")
    # No block yet, so no found line.
    expect(page.locator("#live article .found").first).to_be_hidden()
    expect(page.locator("#live article").first).not_to_contain_text("Height")
    # A solo-only fleet has no window: no Window column. At desktop width the Workers card, with its shared
    # username, is as wide as the pool card.
    expect(page.locator("#live thead th[data-if=windows]")).to_be_hidden()
    expect(page.locator("#live tbody[data-each=devices]")).to_contain_text("2 devices share this username")
    page.set_viewport_size({"width": 1280, "height": 900})
    pool_card = page.locator("#live article.card").first.bounding_box()
    workers_card = page.locator("#live > section.card").bounding_box()
    assert abs(workers_card["width"] - pool_card["width"]) < 1, (workers_card, pool_card)
    page.click("#save")
    expect(page.locator("#fleet-title")).to_have_text("My fleet", use_inner_text=True)
    expect(page.locator("#fleet-more-open")).to_be_focused()
    expect(page.locator("#forget")).to_be_hidden()
    expect(page.locator("#my-fleet")).to_be_visible()
    # Saved, the fleet's worker pages link back to it by the label its tabs show.
    page.locator("#live tbody[data-each=devices] a", has_text="kitchen").click()
    ready(page)
    crumb = page.locator("#worker-head .crumb")
    expect(crumb).to_have_text(f"{listed(address)} ›")
    expect(page.locator("#worker-head h1")).to_have_text("kitchen")
    expect(crumb.locator("a")).to_have_attribute("href", f"/fleet.html#{fleet}")
    worker = "/worker.html#" + urlparse(page.url).fragment
    # The same link, in a browser that has not saved the fleet, names no fleet.
    elsewhere = session(pool)
    other = elsewhere.open(worker)
    ready(other)
    expect(other.locator("#worker-head h1")).to_have_text("Worker")
    expect(other.locator("#worker-head .crumb")).to_be_hidden()
    elsewhere.check()
    # The one fleet an earlier version saved opens as the first saved fleet.
    page.evaluate(
        f"localStorage.removeItem('haysher.fleets'); localStorage.setItem('haysher.fleet', '{fleet}')"
    )
    page.goto(browsing.base + "/fleet.html")
    page.wait_for_url(f"**/fleet.html#{fleet}", timeout=SHOWN_MS)
    ready(page)
    expect(page.locator("#fleet-title")).to_have_text("My fleet", use_inner_text=True)
    assert page.evaluate("localStorage.getItem('haysher.fleet')") is None
    # Forgotten, the fleet's worker pages name it no more.
    open_fleet_removal(page)
    page.click("#remove")
    page.goto(browsing.base + worker)
    ready(page)
    expect(page.locator("#worker-head .crumb")).to_be_hidden()
    sharing.client.close()
    browsing.check()


def test_live_reordering_keeps_focus_and_hidden_devices_in_the_pool_figures(pool, regtest_cluster, session):
    address = regtest_cluster.miner_address(0)
    miners = [Sv1Miner(pool.solo_v1_port, f"{address}.{name}") for name in ("garage", "workshop", "upstairs")]
    fleet = lookup(pool, f"{address}.garage")
    path = f"/api/v1/fleets/{fleet}"
    data = wait_until(lambda: (d := pool.portal.api(path).json) and len(d["devices"]) == 3 and d, 10, "three devices")
    garage, upstairs, workshop = data["devices"]
    garage.update(status="online", last_share_difficulty=1624, best_share_24h=12e6)
    workshop.update(status="online", last_share_difficulty=8916, best_share_24h=9e6)
    upstairs.update(status="offline", connections=0, difficulty=None, best_share_24h=32e6)
    data["pools"][0].update(online=2, last_share_worker=garage["handle"], last_share_at=garage["last_seen_at"],
                            last_share_difficulty=1624, best_share_24h=32e6, best_share=139.54e6)
    # From its 10th share, a 10-minute hashrate whose window still fills shows, marked as filling.
    data["pools"][0]["hash_rate"]["10m"] = {"hash_rate": 1.06e12, "estimating": True, "span_secs": 200, "shares": 40}
    browsing = session(pool)
    browsing.context.route("**" + path, lambda route: route.fulfill(json=data))
    # Control the arrival order and a transient stream failure independently of miner timing.
    browsing.context.add_init_script("""
      window.EventSource = class extends EventTarget {
        constructor() { super(); window.feed = this; }
      };
    """)
    page = browsing.open(f"/fleet.html#{fleet}")
    ready(page)
    readings = page.locator(".readings")
    # The assigned difficulty is on the worker page only, not in the readings or the Workers table.
    expect(readings).not_to_contain_text("Assigned")
    expect(page.locator("#workers thead")).not_to_contain_text("Assigned")
    expect(readings.locator(".fresh")).to_contain_text("garage")
    expect(readings.locator("[data-bind=last_share_difficulty]")).to_have_text("1.62 k")
    expect(readings.locator("[data-bind='hash_rate.10m']")).to_have_text("1.06 TH/s")
    expect(readings.locator(".filling")).to_have_text("filling · 3 of 10 min")
    expect(readings.locator("[data-bind=best_share_24h]")).to_have_text("32.00 M")
    page.locator("#odds summary").click()
    link = page.locator("#workers a", has_text="workshop")
    link.focus()
    page.evaluate("feed.dispatchEvent(new Event('error'))")
    expect(page.locator("#stale")).to_contain_text("interrupted")
    page.evaluate("feed.dispatchEvent(new MessageEvent('fleet', {data: ''}))")
    page.evaluate("(d) => localStorage.setItem('haysher.forgotten.' + d.handle, d.last_seen_at)", upstairs)
    data["devices"].reverse()
    page.evaluate("v => feed.dispatchEvent(new MessageEvent('fleet', {data: JSON.stringify(v)}))", data)
    expect(page.locator("#stale p")).to_have_count(0)
    expect(link).to_be_focused()
    expect(page.locator("#odds details")).to_have_attribute("open", "")
    expect(page.locator("#workers tbody tr")).to_have_count(2)
    expect(readings.locator("[data-bind=best_share_24h]")).to_have_text("32.00 M")
    page.click("#show-forgotten")
    expect(page.locator("#workers tbody tr")).to_have_count(3)
    card = page.locator("#live article").first
    expect(card.locator(".signal")).to_have_text("2 of 3 online")
    expect(card.locator(".readings :is(.fresh, .count):visible")).to_have_count(3)
    for width in (320, 390, 690, 691, 1600):
        page.set_viewport_size({"width": width, "height": 900})
        heading = card.locator("h2").bounding_box()
        signal = card.locator(".signal").bounding_box()
        assert signal["x"] - (heading["x"] + heading["width"]) == pytest.approx(10, abs=1)
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    for miner in miners:
        miner.client.close()
    browsing.check()


def test_worker_card_groups_identity_and_times_across_live_updates(pool, regtest_cluster, session):
    address = regtest_cluster.miner_address(0)
    miner = Sv1Miner(pool.solo_v1_port, f"{address}.garage")
    fleet = lookup(pool, f"{address}.garage")
    [handle] = handles(pool, "V1 authorized")
    path = f"/api/v1/workers/{handle}"
    resource = pool.portal.api(path).json
    resource.update(transports=["V1", "V2-native"], miner="bitaxe")
    now = resource["live"]["last_seen_at"] + 600
    live = resource["live"]
    live.update(status="online", connected_since_at=now - 1200, last_share_at=now - 540)
    browsing = session(pool)
    browsing.context.route("**" + path, lambda route: route.fulfill(json=resource))
    browsing.context.add_init_script(f"""
      Date.now = () => {now} * 1000;
      localStorage.setItem('haysher.fleets', JSON.stringify([{{handle:'{fleet}', label:'Home fleet'}}]));
      localStorage.setItem('haysher.fleet-of.{handle}', '{fleet}');
      localStorage.setItem('haysher.name.{handle}', 'garage');
      window.EventSource = class extends EventTarget {{
        constructor() {{ super(); window.feed = this; }}
      }};
    """)
    page = browsing.open(f"/worker.html#{handle}")
    ready(page)
    card = page.locator("#live")
    heading = card.get_by_role("heading", name="Solo")
    signal = card.locator(".signal")
    identity = page.locator(".worker-name")
    expect(identity).to_have_text("garage · bitaxe · V1 · V2-native")
    footer = card.locator(".readings :is(.fresh, .count):visible")
    time = card.locator(".connection-time")
    forget = page.locator("#forget-worker")
    details = page.locator("#connection")
    hour = page.get_by_role("button", name="1 h", exact=True)
    hour.click()
    details.locator("summary").click()
    expect(time.locator("dd")).to_have_text("20 min")
    expect(forget).to_be_hidden()

    for width in (320, 378, 379, 390, 690, 691, 795, 930, 931, 1600):
        page.set_viewport_size({"width": width, "height": 900})
        title_box, signal_box = heading.bounding_box(), signal.bounding_box()
        assert signal_box["x"] - (title_box["x"] + title_box["width"]) == pytest.approx(10, abs=1)
        expect(footer).to_have_count(4)
        fresh, timing, accepted, refused = [item.bounding_box() for item in footer.all()]
        if width <= 690:
            assert fresh["y"] == pytest.approx(timing["y"], abs=1)
            assert accepted["y"] == pytest.approx(refused["y"], abs=1)
            assert accepted["y"] > fresh["y"]
            assert fresh["x"] == pytest.approx(accepted["x"], abs=1)
            assert timing["x"] == pytest.approx(refused["x"], abs=1)
        else:
            metrics = card.locator(".readings > div:visible:not(.fresh, .count)")
            expect(metrics).to_have_count(4)
            for metric, cell in zip(metrics.all(), (fresh, timing, accepted, refused), strict=True):
                assert metric.bounding_box()["x"] == pytest.approx(cell["x"], abs=1)
                assert cell["y"] == pytest.approx(fresh["y"], abs=1)
            timing_label = time.locator("dt").bounding_box()
            timing_value = time.locator("dd").bounding_box()
            if width <= 930:
                assert timing_value["y"] > timing_label["y"] + timing_label["height"] - 1
            else:
                assert timing_value["x"] > timing_label["x"] + timing_label["width"]
                assert timing_value["y"] < timing_label["y"] + timing_label["height"]
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    page.set_viewport_size(PHONE)

    def snapshot(**values):
        page.evaluate("v => feed.dispatchEvent(new MessageEvent('live', {data: JSON.stringify(v)}))", live | values)

    snapshot(status="idle", connected_since_at=None, connections=2)
    expect(signal).to_have_text("idle, 2 connections")
    expect(time.locator("dd")).to_have_text("–")
    snapshot(status="offline", connected_since_at=None, connections=0, last_seen_at=now - 480)
    expect(signal).to_have_text("offline")
    expect(time.locator("dt")).to_have_text("Last seen")
    expect(time.locator("dd")).to_have_text("8 min ago")
    expect(card.locator(".fresh dd")).to_have_text("9 min ago", use_inner_text=True)
    expect(forget).to_be_visible()
    expect(identity).to_have_text("garage · bitaxe · V1 · V2-native")
    expect(heading).to_be_visible()
    expect(details).to_have_attribute("open", "")
    expect(details.locator("summary")).to_be_focused()
    expect(hour).to_have_attribute("aria-pressed", "true")
    page.evaluate("feed.dispatchEvent(new Event('error'))")
    expect(page.locator("#stale")).to_contain_text("interrupted")
    expect(time.locator("dd")).to_have_text("8 min ago")
    snapshot(status="online", connected_since_at=now - 5)
    expect(page.locator("#stale p")).to_have_count(0)
    expect(time.locator("dt")).to_have_text("Uptime")
    expect(time.locator("dd")).to_have_text("5 s")
    expect(forget).to_be_hidden()

    # A connected device is restored automatically, so Fleet must see the same offline state.
    fleet_path = f"/api/v1/fleets/{fleet}"
    fleet_data = pool.portal.api(fleet_path).json
    fleet_data["devices"][0].update(status="offline", connections=0, last_seen_at=now - 480)
    fleet_data["pools"][0]["online"] = 0
    browsing.context.route("**" + fleet_path, lambda route: route.fulfill(json=fleet_data))
    live.update(status="offline", connected_since_at=None, connections=0, last_seen_at=now - 480)
    snapshot()
    forget.click()
    page.wait_for_url(f"**/fleet.html#{fleet}", timeout=SHOWN_MS)
    page.goto(browsing.base + f"/worker.html#{handle}")
    ready(page)
    expect(forget).to_have_text("Show on the fleet page")
    forget.click()
    expect(forget).to_have_text("Forget")
    miner.client.close()
    browsing.check()


def test_the_worker_page_takes_a_live_event_and_shows_no_address_or_name(pool_factory, regtest_cluster, session):
    # Exercise a real completed chart bucket within the browser timeout.
    pool = pool_factory(overrides={"telemetry": {"rollup_secs": 2}})
    address = regtest_cluster.miner_address(0)
    miner = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    assert miner.submit(miner.share()) is True
    [handle] = handles(pool, "V1 authorized")
    browsing = session(pool)
    page = browsing.open(f"/worker.html#{handle}")
    ready(page)
    live = page.locator("#live")
    expect(live).to_contain_text("online", timeout=SHOWN_MS)
    accepted = live.locator("[data-bind=accepted]").first
    expect(accepted).to_have_text("1", timeout=SHOWN_MS)
    measuring(live)
    share = miner.share()
    assert miner.submit(share) is True
    expect(accepted).to_have_text("2", timeout=SHOWN_MS)
    page.click("#connection summary")
    expect(page.locator("#connection")).to_contain_text("Assigned difficulty")
    expect(page.locator("#connection [data-bind=difficulty]")).not_to_have_text("–")
    for field in ("connected_since_at", "first_seen_at"):
        instant = page.locator(f"#connection time[data-bind={field}]")
        expect(instant).to_have_text(re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d UTC$"))
        expect(instant).to_have_attribute("title", re.compile(r" GMT"))
        expect(instant).to_have_attribute("datetime", re.compile(r":\d\d\.000Z$"))
    zone = page.evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone")
    expect(page.locator("#chart-zone")).to_have_text(f"Local time ({zone})")
    page.click("#odds summary")
    refused = page.locator("#connection p[data-if=last_refused]")
    latest = live.locator("[data-bind=last_share_difficulty]").inner_text()
    expect(refused).to_be_hidden()
    assert miner.rejection(share) is not None
    expect(live.locator("[data-bind=rejected]").first).to_have_text("1", timeout=SHOWN_MS)
    expect(page.locator("#odds details")).to_have_attribute("open", "")
    expect(live.locator("[data-bind=last_share_difficulty]")).to_have_text(latest)
    expect(refused).to_contain_text("a duplicate of a share already sent", timeout=SHOWN_MS)
    expect(page.locator("#chart canvas").first).to_be_visible(timeout=SHOWN_MS)
    plot = page.locator("#chart .plot")
    plot.press("End")
    expect(page.locator("#chart output")).to_contain_text("Refused")
    expect(live.locator(".found")).to_be_hidden()
    expect(page.locator("#worker-head .crumb")).to_be_hidden()
    text = page.locator("body").inner_text()
    assert address.lower() not in text.lower() and short(address) not in text, "no address"
    assert "kitchen" not in text, "no name this browser did not save from the fleet page"
    browsing.check()


def test_refusal_intervals_keep_their_counts_across_ranges_and_widths(pool, regtest_cluster, session):
    address = regtest_cluster.miner_address(0)
    miner = Sv1Miner(pool.solo_v1_port, f"{address}.garage")
    fleet = lookup(pool, f"{address}.garage")
    # End with distinct first and last intervals. At phone width the chart combines buckets.
    period, count = 3600, 716
    start = 1_800_003_600
    counts = {0: 1, 1: 1, 40: 5, count - 2: 4, count - 1: 6}
    data = {
        "pool": "solo", "name": "Solo", "since": start, "until": start + count * period, "period": period,
        "start": [start + i * period for i in range(count)],
        "hash_rate": [1e12] * count, "rejected": [counts.get(i, 0) for i in range(count)],
    }
    second = {**data, "pool": "hybrid", "name": "Hybrid", "rejected": [0] * count}
    # Split the first interval across both pools.
    second["rejected"][0] = 1
    repeated_hour = 1_793_511_000  # 2026-11-01 01:30 in New York, before the clocks turn back.
    zero = {
        **data, "since": repeated_hour, "until": repeated_hour + period, "start": [repeated_hour],
        "hash_rate": [1e12], "rejected": [0],
    }
    browsing = session(pool, timezone_id="America/New_York", locale="en-US", has_touch=True)
    browsing.context.route(
        f"**/api/v1/fleets/{fleet}/series?*",
        lambda route: route.fulfill(json={"pools": [data, second] if route.request.url.endswith("30d") else [zero]}),
    )
    page = browsing.open(f"/fleet.html#{fleet}")
    ready(page)
    plot = page.locator("#chart .plot")
    total = page.locator("#chart .refusals")
    output = page.locator("#chart output")
    page.locator('#chart [data-range="30d"]').click()
    expect(total).to_have_text("18 refused in 30 d · All pools")
    expect(plot).to_be_visible()
    for width in (320, 1280):
        page.set_viewport_size({"width": width, "height": 900})
        page.mouse.move(1, 1)
        plot.scroll_into_view_if_needed()
        plot.press("Home")
        expect(output).to_contain_text("Hybrid 60 h average")
        # Walk the same cursor a reader uses, including its first and last intervals.
        assert plot.evaluate("""(el) => {
          const output = el.closest("section").querySelector("output");
          let sum = 0, previous;
          while (output.textContent !== previous) {
            previous = output.textContent;
            sum += Number(output.textContent.match(/Refused (\\d+)$/)[1]);
            el.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight" }));
          }
          return sum;
        }""") == 18
        expect(total).to_have_text("18 refused in 30 d · All pools")
        if width == 1280:
            plot.press("End")
            edge = output.inner_text()
            bounds = plot.locator(".u-over").bounding_box()
            page.mouse.move(bounds["x"] + bounds["width"] - 1, bounds["y"] + bounds["height"] + 15)
            expect(output).to_have_text(edge)
    page.locator('#chart [data-range="1h"]').click()
    expect(total).to_have_text("0 refused in 1 h")
    plot.press("End")
    expect(output).to_contain_text("Refused 0")
    expect(output).to_contain_text("01:30:00 GMT-4 – Nov 1, 2026, 01:30:00 GMT-5")
    keyboard = output.inner_text()
    plot.locator(".u-over").tap()
    expect(output).to_have_text(keyboard)
    miner.client.close()
    browsing.check()


def test_the_overview_stats_blocks_and_balance_pages_fill(pool, regtest_cluster, session, solution_forcer):
    address = regtest_cluster.miner_address(0)
    miner = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    _, block_hash = solution_forcer(miner)
    wait_until(lambda: pool.block(block_hash).get("result"), 10, "the block answered")
    miner.client.close()
    miner = Sv1Miner(pool.solo_v1_port, f"{address}.kitchen")
    assert miner.submit(miner.share()) is True
    block = pool.portal.api(f"/api/v1/blocks/{block_hash}").json
    found_at = datetime.fromtimestamp(block["found_at"], UTC)
    header = datetime.fromtimestamp(block["header"]["time"], UTC)
    token = pool.issue_token(address)
    browsing = session(pool)

    page = browsing.open("/")
    ready(page)
    expect(page.locator("main")).to_contain_text(f"127.0.0.1:{pool.solo_v1_port}")
    # Headings in sentence case, the pool's name keeping its capital.
    expect(page.locator("section.card:has(#lookup-form) h2")).to_have_text("Look up")
    expect(page.locator("article.card h2").first).to_have_text("Solo setup", use_inner_text=True)
    # With no fleet saved, the lookup follows the intro.
    expect(page.locator("main > h1 + #lookup")).to_have_count(1)
    # Each pool's URLs, then their host and ports apart, as a miner's settings ask for them: a pool that takes
    # both protocols says which port is for which.
    setup = page.locator("article.card").first
    expect(setup.locator("dt")).to_have_text(
        ["Stratum V1", "Stratum V2", "Stratum Host", "Stratum Port (V1)", "Stratum Port (V2)"]
    )
    expect(setup.locator("code[data-bind=stratum_host]")).to_have_text("127.0.0.1")
    expect(setup.locator("code[data-bind=stratum_v1_port]")).to_have_text(str(pool.solo_v1_port))
    expect(setup.locator("code[data-bind=stratum_v2_port]")).to_have_text(str(pool.solo_v2_port))
    expect(setup.locator("a[href='#authority-key']")).to_be_visible()
    # The share difficulty floor and ceiling, as configured, in a form d=N takes: 1000000, not 1,000,000 or 1.00 M.
    floor, ceiling = (repr(pool.config["vardiff"][bound]).removesuffix(".0") for bound in ("floor", "ceiling"))
    expect(page.locator("#share-difficulty")).to_contain_text(
        f"The pool's floor is currently {floor} and its ceiling {ceiling}."
    )
    expect(page.locator("#miner-settings dd").nth(1)).to_have_text(
        "x or empty for none, or a fleet password of 8 characters or more to keep your fleet page private"
    )
    # A long value keeps its Copy button beside it, level with its first line, at phone and desktop width.
    for viewport in (PHONE, {"width": 1280, "height": 900}):
        page.set_viewport_size(viewport)
        v2 = page.locator("article.card dd.copy").nth(1)
        code, button = v2.locator("code").bounding_box(), v2.locator("button").bounding_box()
        assert button["x"] >= code["x"] + code["width"], (viewport, code, button)
        assert button["y"] < code["y"] + code["height"] and code["y"] < button["y"] + button["height"], (
            viewport, code, button,
        )
    page.set_viewport_size(PHONE)
    # The round's figures are on the stats page, not the overview.
    expect(page.locator("#round")).to_have_count(0)
    expect(notice(page)).to_have_count(0)

    page = browsing.open("/stats.html")
    ready(page)
    expect(page.locator("main")).to_contain_text(listed(address), timeout=SHOWN_MS)
    # The round: the pool's own figures, without [group], and the block its round started at.
    card = page.locator("#round")
    expect(card).to_contain_text("1 worker in 1 fleet", timeout=SHOWN_MS, use_inner_text=True)
    expect(card).to_contain_text("ago, block")
    expect(card.locator("time")).to_have_text(re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d UTC$"))
    expect(card.locator("a[href='/blocks.html']:visible")).to_have_text("1")
    expect(card).not_to_contain_text("reporting", use_inner_text=True)
    # One Best shares card: this round's list by default, the last 24 hours' one press away, and remembered.
    card = page.locator("#best-shares")
    expect(card.locator("h2")).to_have_text("Best shares")
    expect(card.locator("button[data-list=round]")).to_have_attribute("aria-pressed", "true")
    expect(card.locator("div[data-list=last_24h]")).to_be_hidden()
    for tab in ("round", "last_24h"):
        card.locator(f"button[data-list={tab}]").click()
        table = card.locator(f"div[data-list={tab}]")
        expect(table.get_by_role("columnheader", name="When (UTC)")).to_be_visible()
        when = table.locator("time").first
        expect(when).to_have_attribute("datetime", re.compile(r":\d\d\.000Z$"))
        expect(when).to_have_attribute("title", re.compile(r" GMT"))
        expect(when).to_have_text(datetime.fromisoformat(when.get_attribute("datetime")).strftime("%Y-%m-%d %H:%M"))
    expect(card.locator("div[data-list=round]")).to_be_hidden()
    day = card.locator("div[data-list=last_24h]")
    expect(day).to_contain_text(listed(address))
    # A worker connected under 10 minutes has no hashrate yet.
    expect(day.locator("td[data-bind=hash_rate]").first).to_have_text("–")
    page = browsing.open("/stats.html")
    ready(page)
    expect(page.locator("#best-shares button[data-list=last_24h]")).to_have_attribute("aria-pressed", "true")
    page = browsing.open("/stats.html#best-round")
    ready(page)
    expect(page.locator("#best-shares button[data-list=round]")).to_have_attribute("aria-pressed", "true")

    # The fleet and the worker that found the block say so at the top of their pool cards, and their best share,
    # the block's, reads "> 100%" of the network difficulty.
    # Their "see Blocks" link scrolls to the blocks and keeps the handle in the address: as "#blocks", the page
    # would load again for no fleet. A block table leads with the height, find time and hash and ends with the status and
    # pool, and a solo block's leaves out the amounts to the pool and allocated, which it has none of. The figures
    # at the find follow the amount to the finder. The fleet page names its finder as the username reads, the
    # address shortened; the worker page's rows are all its own device's, so it has no Finder column.
    columns = [
        "Height", "Found (UTC)", "Hash", "Finder", "Miner", "To finder, BTC", "Finder hashrate", "Hash difficulty",
        "Network difficulty", "Maturity", "Status", "Pool",
    ]
    fleet = lookup(pool, f"{address}.kitchen")
    worker = block["finder"]
    own = [column for column in columns if column != "Finder"]
    for path, found, shown, finder in [
        (f"/fleet.html#{fleet}", "#live article .found", columns, f"{listed(address)}.kitchen"),
        (f"/worker.html#{worker}", "#live .found", own, None),
    ]:
        page = browsing.open(path)
        ready(page)
        expect(page.locator(found).first).to_have_text(
            "1 block found · see Blocks ↓", timeout=SHOWN_MS, use_inner_text=True
        )
        expect(page.locator(found).first.locator("a")).to_have_attribute("href", "#blocks")
        expect(page.locator("#odds")).to_contain_text("> 100%")
        expect(page.locator("#blocks tbody tr").first).to_be_attached(timeout=SHOWN_MS)
        page.locator(found).first.locator("a").click()
        expect(page.locator("#blocks tbody tr").first).to_be_in_viewport(timeout=SHOWN_MS)
        assert page.url == browsing.base + path, page.url
        expect(page.locator(found).first).to_be_visible()
        expect(page.locator("#blocks thead th:visible")).to_have_text(shown)
        expect(page.locator("#blocks time").first).to_have_text(found_at.strftime("%Y-%m-%d %H:%M:%S"))
        if finder:
            cell = page.locator("#blocks tbody tr").first.locator("td").nth(3)
            expect(cell).to_have_text(finder, use_inner_text=True)
            expect(cell.locator("a")).to_have_attribute("href", f"/worker.html#{worker}")

    page = browsing.open("/blocks.html")
    expect(page.locator("#blocks tbody tr").first).to_be_visible(timeout=SHOWN_MS)
    expect(page.locator("#blocks")).to_contain_text(f"{block_hash[:8]}…")
    expect(page.locator("#blocks thead th:visible")).to_have_text(columns)
    expect(page.locator("#blocks time").first).to_have_text(found_at.strftime("%Y-%m-%d %H:%M:%S"))
    assert any(url.endswith("/api/v1/group/blocks?order=found_at") for url in browsing.urls)
    # The note on the table's columns shows with the table.
    expect(page.locator("#blocks-intro p.muted")).to_be_visible()
    # The table stays in the page's column, as wide as the other sections, and scrolls sideways on a phone.
    page.set_viewport_size({"width": 1280, "height": 900})
    table, column = page.locator("#blocks").bounding_box(), page.locator("#blocks-intro").bounding_box()
    assert (table["x"], table["width"]) == (column["x"], column["width"]), (table, column)
    page.set_viewport_size(PHONE)
    # The finder, by its address shortened as the stats list it, links to its worker's page on this portal, and
    # the hash to the block's page. Both difficulties read as figures.
    finder = page.locator("#blocks tbody td a.hash[data-link=finder_link]").first
    expect(finder).to_have_text(listed(address))
    expect(finder).to_have_attribute("href", re.compile(rf"^{re.escape(browsing.base)}/worker\.html#\w+$"))
    for field in ("hash_difficulty", "network_difficulty"):
        expect(page.locator(f"#blocks tbody td[data-bind={field}]").first).to_have_text(re.compile(r"^\d"))
    expect(page.locator(f"#blocks tbody td.hash a[href='{browsing.base}/block.html#{block_hash}']")).to_have_count(1)

    page = browsing.open(f"/block.html#{block_hash}")
    expect(page.locator("#block")).to_contain_text("The node accepted the block.", timeout=SHOWN_MS)
    expect(page.locator("#block")).to_contain_text("The finder")
    expect(page.locator("#block")).to_contain_text(listed(address))
    when, local = page.locator("#block time[data-bind=found_at]").all()
    expect(when).to_have_text(found_at.strftime("%Y-%m-%d %H:%M:%S UTC"))
    expect(when).to_have_attribute("datetime", found_at.isoformat(timespec="milliseconds").replace("+00:00", "Z"))
    expect(local).to_be_visible()
    expect(local).to_have_text(when.get_attribute("title"))
    expect(page.locator("#block time[data-bind='header.time']")).to_have_text(header.strftime("%Y-%m-%d %H:%M:%S UTC"))
    page.set_viewport_size({"width": 320, "height": 844})
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")

    page = browsing.open("/balance.html")
    page.fill("input[name=token]", token)
    page.click("#balance-form button")
    expect(page.locator("#balance-result")).to_be_visible(timeout=SHOWN_MS)
    for url in browsing.urls:
        assert token not in url, url
    browsing.check(NO_GROUP, NO_GROUP_BLOCKS, NO_GROUP_STATS)
    miner.client.close()


@pytest.mark.parametrize(("zone", "local_text"), [
    ("UTC", r"Dec 31, 2026, 23:59:58 GMT(?:\+0)?"),
    ("Europe/Istanbul", r"Jan 1, 2027, 02:59:58 GMT\+3"),
    ("America/New_York", "Dec 31, 2026, 18:59:58 GMT-5"),
])
def test_block_lists_show_the_same_utc_second_in_every_zone(pool, session, zone, local_text):
    browsing = session(pool, timezone_id=zone, locale="en-US", has_touch=True)
    first = {
        "height": 1206, "hash": f"{1206:064x}", "found_at": 1_798_761_598, "pool": "solo", "pool_name": "Solo",
        "status": "confirmed_immature", "finder_sats": 312500000, "pool_sats": None, "allocated_sats": None,
        "blocks_to_maturity": 42, "instance": {"this": False, "label": "West", "link": "https://west.example.com"},
    }
    legacy = {**first, "height": 1204, "hash": f"{1204:064x}"}
    del legacy["found_at"]
    blocks = []
    browsing.context.route(
        "**/api/v1/group/blocks?order=found_at", lambda route: route.fulfill(json={"blocks": blocks}),
    )
    page = browsing.open("/blocks.html")
    expect(page.locator("#blocks")).to_contain_text("No blocks yet.")
    assert page.locator("#blocks table").is_hidden()
    blocks = [
        first, {**first, "height": 1205, "hash": f"{1205:064x}", "found_at": 1_798_761_558}, legacy,
        *[{**first, "height": n, "hash": f"{n:064x}", "found_at": first["found_at"] - n} for n in range(197)],
    ]
    page.evaluate("document.dispatchEvent(new Event('haysher:tip'))")
    rows = page.locator("#blocks tbody tr")
    expect(rows).to_have_count(200)
    expect(page.get_by_role("columnheader", name="Found (UTC)")).to_be_visible()
    time = rows.nth(0).locator("time")
    expect(time).to_have_text("2026-12-31 23:59:58")
    expect(time).to_have_attribute("datetime", "2026-12-31T23:59:58.000Z")
    expect(time).to_have_attribute("title", re.compile(f"^{local_text}$"))
    expect(rows.nth(1).locator("time")).to_have_text("2026-12-31 23:59:18")
    missing = rows.nth(2).locator(".found-time")
    expect(missing).to_have_text("–", use_inner_text=True)
    expect(missing.locator("[title],[datetime]")).to_have_count(0)
    expect(rows.nth(2).locator("td.hash a")).to_have_attribute("href", f"https://west.example.com/block.html#{legacy['hash']}")
    assert not [url for url in browsing.urls if "/api/v1/blocks/" in url]

    for width in (320, 390, 1280):
        page.set_viewport_size({"width": width, "height": 900})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        assert time.evaluate("""time => {
          const cell = time.closest("td").getBoundingClientRect();
          const scroll = time.closest(".scroll").getBoundingClientRect();
          return [...time.children].every(part => {
            const r = part.getBoundingClientRect();
            return r.left >= scroll.left && r.right <= Math.min(cell.right, scroll.right) && r.height < 25;
          });
        }""")
    browsing.check()


def test_a_healthy_solo_pool_shows_no_state_text_no_balance_and_no_payouts(pool_factory, session):
    pool = pool_factory(overrides=SOLO_ONLY)
    browsing = session(pool)
    page = browsing.open("/")
    ready(page)
    # The intro's heading is the page's one h1, and its first content.
    expect(page.locator("h1")).to_have_count(1)
    first = page.evaluate(
        "[...document.querySelector('main').children].find((e) => e.id !== 'health-notice').outerHTML"
    )
    assert first.startswith("<h1>"), first
    expect(page.locator("#payouts")).to_have_count(0)
    # The footer and the Balance link follow the same read of the pool.
    expect(page.locator("#footer [data-bind=network]")).to_have_text("regtest", timeout=SHOWN_MS)
    expect(page.locator("#balance-link")).to_be_hidden()
    for path in ("/", "/stats.html", "/blocks.html"):
        page = browsing.open(path)
        if path == "/blocks.html":
            expect(page.locator("#blocks [data-if=loading]")).to_be_hidden(timeout=SHOWN_MS)
            # With no blocks, no note on the table's columns either.
            expect(page.locator("#blocks [data-if=none]")).to_be_visible()
            expect(page.locator("#blocks-intro p.muted")).to_be_hidden()
        else:
            ready(page)
        expect(notice(page)).to_have_count(0)
        shown = text(page).lower()
        assert not [phrase for phrase in STATE_PHRASES if phrase.lower() in shown], path
    browsing.check(NO_GROUP, NO_GROUP_BLOCKS, NO_GROUP_STATS)


def test_the_authority_key_card_shows_only_where_a_pool_serves_v2(pool_factory, session):
    card = "section.card:has(h2:text-is('Stratum V2 authority key'))"
    for overrides, shown in [
        (SOLO_ONLY, True),
        ({"pools": {"solo": {"v2": None}, "pooled": None, "hybrid": None}}, False),
    ]:
        pool = pool_factory(overrides=overrides)
        browsing = session(pool)
        page = browsing.open("/")
        ready(page)
        setup = page.locator("article.card").first
        if shown:
            expect(page.locator(card)).to_be_visible()
            expect(page.locator(f"{card} code.key").first).not_to_have_text("–")
        else:
            expect(page.locator(card)).to_be_hidden()
            # A V1-only pool's one port needs no protocol named, and no key.
            expect(setup.locator("dt:visible")).to_have_text(
                ["Stratum V1", "Stratum Host", "Stratum Port"], use_inner_text=True
            )
            expect(setup.locator("a[href='#authority-key']")).to_be_hidden()
        browsing.check(NO_GROUP, NO_GROUP_BLOCKS, NO_GROUP_STATS)


def test_a_site_may_replace_the_setup_cards_and_show_the_key_card_only_for_a_coming_key(
    pool_factory, session, tmp_path
):
    # A site that gives the settings in its own card after the lookup: no setup or miner settings cards, and the
    # key card only while a key change is announced.
    overlay = tmp_path / "overlay"
    (overlay / "partials").mkdir(parents=True)
    (overlay / "partials" / "intro.html").write_text("<h1>{{name}}</h1>\n")
    (overlay / "partials" / "connect.html").write_text(
        '<section class="card" id="connect"><p id="miner-settings">Settings</p></section>\n'
    )
    (overlay / "partials" / "setup.html").write_text("")
    (overlay / "partials" / "miner-settings.html").write_text("")
    (overlay / "partials" / "authority-key.html").write_text(
        '<section class="card" id="authority-key" data-if="next_authority_key" hidden>\n'
        '  <p>New key <code data-bind="next_authority_key.key"></code></p>\n</section>\n'
    )
    pool = pool_factory(overrides={**SOLO_ONLY, "portal": {"overlay": str(overlay)}})
    browsing = session(pool)
    page = browsing.open("/")
    ready(page)
    expect(page.locator("article.card")).to_have_count(0)
    expect(page.locator("#miner-settings")).to_have_text("Settings")
    expect(page.locator("#authority-key")).to_be_hidden()
    expect(page.locator("#lookup + #connect")).to_be_visible()
    # A returning visitor's lookup stays before the site's card.
    page.evaluate(f"localStorage.setItem('haysher.fleets', JSON.stringify([{{handle: '{'a' * 16}', label: null}}]))")
    page.reload()
    ready(page)
    expect(page.locator("#lookup + #connect")).to_be_visible()
    browsing.check(NO_GROUP, NO_GROUP_BLOCKS, NO_GROUP_STATS)

    new = make_next_key(pool)
    pool.config["public"] = {"authority_switch": SWITCH}
    pool.restart()
    page = browsing.open("/")
    ready(page)
    expect(page.locator("#authority-key code")).to_have_text(new)
    browsing.check(NO_GROUP, NO_GROUP_BLOCKS, NO_GROUP_STATS)


def test_payout_terms_show_balance_and_the_payouts_card_with_only_the_status_that_applies(
    pool, pool_factory, fresh_node, session
):
    # The harness runs no payouts: the card says so, and holds no payout status.
    browsing = session(pool)
    page = browsing.open("/")
    ready(page)
    expect(page.locator("#balance-link")).to_be_visible(timeout=SHOWN_MS)
    expect(page.locator("#payouts")).to_contain_text("Not enabled on this pool yet")
    expect(page.locator("#payouts dt", has_text="Status")).to_have_count(0)
    assert "Payouts are" not in text(page)
    browsing.check()
    # With payouts, the card holds at most one status, the one the pool reported, and no "not enabled".
    paying = start(pool_factory, fresh_node)
    browsing = session(paying)
    page = browsing.open("/")
    ready(page)
    expect(page.locator("#payouts")).to_contain_text("Schedule")
    assert page.locator("#payouts dt", has_text="Status").count() <= 1
    assert "Not enabled" not in text(page)
    browsing.check()


def test_the_health_notice_warns_of_an_outage_on_each_page_and_clears_once_work_is_back(
    pool_factory, fresh_node, session
):
    pool = pool_factory(node=fresh_node, overrides=FAST_TIMEOUTS)
    health = lambda: pool.portal.api("/api/v1/health").json["checks"]["work"]
    wait_until(health, 10, "work from the node")
    fresh_node.stop()
    wait_until(lambda: health() is False, 30, "the outage")
    browsing = session(pool)
    pages = []
    for path in ("/", "/stats.html", "/blocks.html"):
        page = browsing.open(path, clock=True)
        expect(page.locator("#health-notice .outage")).to_contain_text("no new work", timeout=SHOWN_MS)
        pages.append(page)
    # The node returns on a fresh chain, its datadir being tmpfs.
    fresh_node.up()
    fresh_node.chain.mine(1, fresh_node.address("operator"))
    wait_until(health, 30, "work again")
    for page in pages:
        page.clock.run_for(HEALTH_EVERY_MS)
        expect(notice(page)).to_have_count(0, timeout=SHOWN_MS)
    browsing.check(NO_GROUP, NO_GROUP_BLOCKS, NO_GROUP_STATS, NO_WORK)


def test_the_health_notice_says_the_status_is_unknown_after_two_failed_checks(pool, session):
    browsing = session(pool)
    page = browsing.open("/", clock=True)
    ready(page)
    page.route("**/api/v1/health", lambda route: route.abort())
    health_fails = lambda: page.expect_event("requestfailed", lambda request: "/api/v1/health" in request.url)
    # One failed check changes nothing: a single slow read does not flicker.
    with health_fails():
        page.clock.run_for(HEALTH_EVERY_MS)
    page.wait_for_timeout(500)
    expect(notice(page)).to_have_count(0)
    with health_fails():
        page.clock.run_for(HEALTH_EVERY_MS)
    unknown = page.locator("#health-notice p[role=status]")
    expect(unknown).to_contain_text("Pool status unknown: the last check that answered was at", timeout=SHOWN_MS)
    expect(unknown.locator("time")).to_have_text(re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d UTC$"))
    page.unroute("**/api/v1/health")
    page.clock.run_for(HEALTH_EVERY_MS)
    expect(notice(page)).to_have_count(0, timeout=SHOWN_MS)
    browsing.check()


def test_the_overview_says_the_pools_details_are_unavailable_and_keeps_its_intro_and_lookup(pool, session):
    browsing = session(pool)
    browsing.context.route(
        "**/api/v1/pool",
        lambda route: route.fulfill(status=503, json={"error": "unavailable", "message": "unavailable"}),
    )
    page = browsing.open("/")
    expect(page.locator("[data-state=failed]")).to_have_text(
        "The pool's details are temporarily unavailable. Try again in a minute.", timeout=SHOWN_MS, use_inner_text=True
    )
    expect(page.locator("h1")).to_have_count(1)
    expect(page.locator("h1")).to_be_visible()
    # The lookup reads nothing from the pool resource, so it stays.
    expect(page.locator("#lookup-form")).to_be_visible()
    # The health check still answers: the pool is not said to be down.
    page.wait_for_timeout(1_000)
    expect(notice(page)).to_have_count(0)
    browsing.check((503, "/api/v1/pool"))
