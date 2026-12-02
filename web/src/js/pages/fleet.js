// The fleet page, fleet.html: reads the fleet its address names, or the saved fleet this browser opened last,
// fills the page from its resource and then its stream, and starts its chart and blocks. A lookup saves a fleet
// for "My fleet"; the page keeps each saved fleet's label and each device's name, which the worker page shows:
// the pool never sends a worker's name with the worker. A fleet opened from a link is not saved unless asked.

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import { attachBlocks } from "../blocks.js";
import { attachChart } from "../chart.js";
import { handle, myFleet, reloadOnHandleChange } from "../common.js";
import * as f from "../format.js";
import * as store from "../store.js";

const page = document.querySelector("main");

// The formats the page's HTML names beyond format.js's: a pool by its name, a device's status, and how long
// an offline device stays: "the last 7 days", or "the last day".
const formats = (data) => ({
  pool: (id) => data.pools.find((p) => p.pool === id)?.name || id,
  device: (d) => f.status(d.status, d.last_seen_at),
  lastDays: (n) => (n === 1 ? "day" : `${n} days`),
});

// The fleet's places on the stats page's lists, in the page's order, leaving out each list it is not on.
const ranks = (r) => {
  const lists = ["best_share", "best_share_24h", "hash_rate"].filter((list) => r?.[list] != null);
  return lists.map((list, i) => ({ list, rank: r[list], last: i === lists.length - 1 }));
};

// The name a saved fleet's tab shows: its address cut to the first 6 and last 4 characters, as the stats page
// shows a fleet to everyone, marked "private" for a private fleet, since an address's open and private fleets
// share it; the handle's first 6 characters for a fleet recorded before addresses were.
function label(resource, fleet) {
  const a = resource.address;
  const name = a ? (a.length <= 13 ? a : `${a.slice(0, 6)}…${a.slice(-4)}`) : fleet.slice(0, 6);
  return resource.private ? `${name} · private` : name;
}

// The page's head: the saved fleets' tabs, with two or more, the title, and "Forget" or "Save to my fleets".
function head(resource, fleet) {
  const saved = store.fleets();
  const isSaved = saved.some((entry) => entry.handle === fleet);
  const fleets = saved.map((entry) => ({
    handle: entry.handle,
    label: entry.label || entry.handle.slice(0, 6),
    current: entry.handle === fleet ? "current" : null,
  }));
  const tabs = document.getElementById("fleets");
  bind(tabs, { many: fleets.length > 1, fleets });
  tabs.querySelector("a.current")?.setAttribute("aria-current", "page");
  bind(document.getElementById("fleet-title"), { saved: isSaved });
  bind(document.getElementById("fleet-head"), { ...resource, saved: isSaved });
  myFleet();
}

async function open(fleet) {
  const resource = await api.get(`/fleets/${fleet}`);
  // A fleet a lookup saved moves first, its label set; one opened from a link is shown, not saved.
  store.touchFleet(fleet, label(resource, fleet));

  // The resource, then each stream event: the same figures, without the fleet's handle and address. The
  // devices this browser forgot are left out of the table, and a note under it says how many. A row that
  // several connections share says so.
  const live = document.getElementById("live");
  let latest = resource;
  const draw = (data) => {
    latest = data;
    const devices = data.devices
      .filter((device) => !store.forgotten(device.handle, device))
      .map((device) => ({
        ...device,
        shared: device.connections > 1 ? `${device.connections} devices share this username` : null,
      }));
    const hidden = data.devices.length - devices.length;
    const forgotten = hidden === 0 ? null : hidden === 1 ? "1 forgotten device hidden." : `${hidden} forgotten devices hidden.`;
    // The Window column shows only when a listed device has a window: a solo-only fleet never has one.
    const windows = devices.some((device) => device.window);
    bind(live, { ...data, devices, listed: data.devices, forgotten, windows }, formats(data));
    for (const device of data.devices) if (device.name) store.set(store.NAME + device.handle, device.name);
  };
  // "Show" remembers the hidden devices again.
  document.getElementById("show-forgotten").addEventListener("click", () => {
    for (const device of latest.devices) store.remove(store.FORGOTTEN + device.handle);
    draw(latest);
  });
  // Back from a worker page can show this page from the browser's cache, without running this script again.
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) draw(latest);
  });
  head(resource, fleet);
  bind(document.getElementById("open-fleet"), resource);
  bind(document.getElementById("ranks"), { ranks: ranks(resource.ranks) });
  draw(resource);
  state(page, "ready");

  // "Save to my fleets" saves a fleet opened from a link.
  document.getElementById("save").addEventListener("click", () => {
    store.addFleet(fleet, label(resource, fleet));
    head(resource, fleet);
  });
  // "Forget" removes this fleet alone and opens the next saved one, or the overview when none is left, out of
  // the tab's history too, so Back cannot show the forgotten fleet as saved.
  document.getElementById("forget").addEventListener("click", () => {
    store.removeFleet(fleet);
    const next = store.fleets()[0];
    location.replace(next ? `/fleet.html#${next.handle}` : "/");
  });

  attachChart(document.getElementById("chart"), `/fleets/${fleet}/series`);
  attachBlocks(document.getElementById("blocks"), `/fleets/${fleet}/blocks`);
  api.stream(`/fleets/${fleet}/events`, "fleet", draw);
}

reloadOnHandleChange();
// fleet.html alone opens the saved fleet opened last, under its own address, so it can be bookmarked or shared.
const fleet = location.hash ? handle() : store.fleets()[0]?.handle;
if (!fleet || !/^[a-z2-7]{16}$/.test(fleet)) {
  state(page, location.hash ? "not-found" : "none");
} else {
  if (!location.hash) history.replaceState(null, "", `#${fleet}`);
  open(fleet).catch((e) => state(page, e instanceof api.ApiError && e.code === "not_found" ? "not-found" : "failed"));
}
