// The fleet page, fleet.html: reads the fleet its address names, fills the page from its resource and then its
// stream, and starts its chart and blocks. Without a fleet in its address, it shows "My fleets", a summary of the
// fleets this browser saved, when there are two or more, and opens the one when there is one. A lookup saves a
// fleet for "My fleet"; the page keeps each saved fleet's label and each device's name, which the worker page
// shows: the pool never sends a worker's name with the worker. A fleet opened from a link is not saved unless
// asked. The page has the lookup too, to add a fleet.

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import { attachBlocks } from "../blocks.js";
import { attachChart } from "../chart.js";
import { handle, myFleet, reloadOnHandleChange } from "../common.js";
import * as f from "../format.js";
import { attachLookup } from "../lookup.js";
import * as store from "../store.js";

const page = document.querySelector("main");

// "Add a fleet", the lookup's card: shown at the foot of the summary, or of a page that has no fleet to show.
const adder = document.getElementById("add-fleet");

// The formats the page's HTML names beyond format.js's: a pool by its name, a device's status, and how long
// an offline device stays: "the last 7 days", or "the last day".
const formats = (data) => ({
  pool: (id) => data.pools.find((p) => p.pool === id)?.name || id,
  device: (d) => f.status(d.status, d.last_seen_at),
  lastDays: (n) => (n === 1 ? "day" : `${n} days`),
});

// The name a saved fleet's tab shows: its address cut to the first 6 and last 4 characters, as the stats page
// shows a fleet to everyone, marked "private" for a private fleet, since an address's open and private fleets
// share it; the handle's first 6 characters for a fleet recorded before addresses were.
function label(resource, fleet) {
  const a = resource.address;
  const name = a ? f.listedAddress(a) : fleet.slice(0, 6);
  return resource.private ? `${name} · private` : name;
}

// The saved fleets' tabs, with two or more: "All fleets", then each saved fleet in the order it was saved. The
// one `fleet` names is marked, or "All fleets" on the summary, where `fleet` is null.
function tabs(fleet) {
  const fleets = store.fleets().map((entry) => ({
    handle: entry.handle,
    label: entry.label || entry.handle.slice(0, 6),
    current: entry.handle === fleet ? "current" : null,
  }));
  const nav = document.getElementById("fleets");
  bind(nav, { many: fleets.length > 1, all: fleet === null ? "current" : null, fleets });
  for (const link of nav.querySelectorAll("a")) link.removeAttribute("aria-current");
  nav.querySelector("a.current")?.setAttribute("aria-current", "page");
}

// The page's head: the tabs, the title, and "Forget" or "Save to my fleets".
function head(resource, fleet) {
  const isSaved = store.saved(fleet);
  tabs(fleet);
  bind(document.getElementById("fleet-title"), { saved: isSaved });
  bind(document.getElementById("fleet-head"), { ...resource, saved: isSaved });
  myFleet();
}

async function open(fleet) {
  const resource = await api.get(`/fleets/${fleet}`);
  // A saved fleet gets its label, in its place among the tabs; one opened from a link is shown, not saved.
  store.labelFleet(fleet, label(resource, fleet));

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
    // A pool's 1-minute hashrate is marked while its minute is filling.
    const pools = data.pools.map((p) => ({ ...p, filling: f.filling(p.hash_rate["1m"]) }));
    bind(live, { ...data, pools, devices, listed: data.devices, forgotten, windows }, formats(data));
    for (const device of data.devices) {
      if (device.name) store.set(store.NAME + device.handle, device.name);
      store.set(store.FLEET_OF + device.handle, fleet);
    }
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
  draw(resource);
  state(page, "ready");

  // "Save to my fleets" saves a fleet opened from a link.
  document.getElementById("save").addEventListener("click", () => {
    store.addFleet(fleet, label(resource, fleet));
    head(resource, fleet);
  });
  // "Add a fleet" shows the lookup under the fleet's head, ready for a username.
  document.getElementById("add-fleet-open").addEventListener("click", () => {
    document.getElementById("fleet-head").after(adder);
    adder.hidden = false;
    adder.querySelector("input").focus();
  });
  // "Forget" removes this fleet alone and opens the summary while two or more fleets remain, the one left when
  // one does, or the overview when none is left, out of the tab's history too, so Back cannot show the forgotten
  // fleet as saved.
  document.getElementById("forget").addEventListener("click", () => {
    store.removeFleet(fleet);
    for (const device of latest.devices) {
      if (store.get(store.FLEET_OF + device.handle) === fleet) store.remove(store.FLEET_OF + device.handle);
    }
    const left = store.fleets();
    location.replace(left.length > 1 ? "/fleet.html" : left.length === 1 ? `/fleet.html#${left[0].handle}` : "/");
  });

  attachChart(document.getElementById("chart"), `/fleets/${fleet}/series`);
  attachBlocks(document.getElementById("blocks"), `/fleets/${fleet}/blocks`, { address: resource.address });
  api.stream(`/fleets/${fleet}/events`, "fleet", draw);
}

// One saved fleet's figures for the summary, from its fleet resource: its workers online and its 10-minute
// hashrate, summed over its pools as the engine sums workers' (still filling while every pool's is), and the
// best of its pools' best shares. A fleet with no worker online is greyed.
function figures(resource) {
  const pools = resource.pools;
  const online = pools.reduce((sum, p) => sum + p.online, 0);
  const total = pools.reduce((sum, p) => sum + p.total, 0);
  const windows = pools.map((p) => p.hash_rate["10m"]);
  const bests = pools.map((p) => p.best_share).filter((best) => best !== null);
  return {
    workers: `${online} of ${total} online`,
    hash_rate: pools.length
      ? {
          hash_rate: windows.reduce((sum, w) => sum + w.hash_rate, 0),
          estimating: windows.every((w) => w.estimating),
          shares: windows.reduce((sum, w) => sum + w.shares, 0),
        }
      : null,
    best_share: bests.length ? Math.max(...bests) : null,
    status: online === 0 ? "offline" : null,
  };
}

// "My fleets": the saved fleets in their order, each read from its fleet resource at once and again every 30 s,
// with no stream, since a client address may hold only a few. Each read also sets the fleet's label, in place.
// A read that fails keeps the row's last figures; a fleet the pool does not know reads "not found".
const SUMMARY_EVERY_MS = 30_000;
function summary() {
  const read = new Map();
  const draw = () => {
    tabs(null);
    const fleets = store.fleets().map((entry) => ({
      handle: entry.handle,
      label: entry.label || entry.handle.slice(0, 6),
      workers: null,
      hash_rate: null,
      best_share: null,
      status: null,
      ...read.get(entry.handle),
    }));
    bind(document.getElementById("summary"), { fleets });
  };
  const refresh = async () => {
    const saved = store.fleets();
    const answers = await Promise.allSettled(saved.map((entry) => api.get(`/fleets/${entry.handle}`)));
    answers.forEach((answer, i) => {
      const fleet = saved[i].handle;
      if (answer.status === "fulfilled") {
        read.set(fleet, figures(answer.value));
        store.labelFleet(fleet, label(answer.value, fleet));
      } else if (answer.reason instanceof api.ApiError && answer.reason.code === "not_found") {
        read.set(fleet, { workers: "not found", hash_rate: null, best_share: null, status: "offline" });
      }
    });
    draw();
  };
  draw();
  state(page, "fleets");
  adder.hidden = false;
  refresh();
  setInterval(refresh, SUMMARY_EVERY_MS);
  // Back from a fleet page can show this page from the browser's cache, without running this script again.
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) refresh();
  });
}

reloadOnHandleChange();
attachLookup();
// fleet.html alone shows the summary with two or more saved fleets, and opens the one saved fleet under its own
// address, so it can be bookmarked or shared.
const saved = store.fleets();
const fleet = location.hash ? handle() : saved.length === 1 ? saved[0].handle : null;
if (!location.hash && saved.length > 1) {
  summary();
} else if (!fleet || !/^[a-z2-7]{16}$/.test(fleet)) {
  state(page, location.hash ? "not-found" : "none");
  adder.hidden = false;
} else {
  if (!location.hash) history.replaceState(null, "", `#${fleet}`);
  open(fleet).catch((e) => {
    const notFound = e instanceof api.ApiError && e.code === "not_found";
    state(page, notFound ? "not-found" : "failed");
    adder.hidden = !notFound;
  });
}
