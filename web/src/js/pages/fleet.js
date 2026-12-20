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
import { readings, details, deviceSuffix, stale } from "../monitor.js";
import { attachLookup } from "../lookup.js";
import * as store from "../store.js";

const page = document.querySelector("main");

const byId = (id) => document.getElementById(id);
const adder = byId("add-fleet");
const close = byId("close-lookup");
let opener;
function dismiss() {
  if (!opener) return;
  adder.hidden = true;
  adder.querySelector("form").reset();
  bind(byId("lookup-answer"), {});
  opener.setAttribute("aria-expanded", "false");
  opener.focus();
  opener = null;
}
close.addEventListener("click", dismiss);
for (const button of [byId("add-from-list"), byId("add-fleet-open")]) {
  button.addEventListener("click", () => {
    if (!adder.hidden) return dismiss();
    opener = button;
    byId("confirm").hidden = true;
    byId("forget").setAttribute("aria-expanded", "false");
    button.parentElement.closest(".line").after(adder);
    adder.hidden = close.hidden = false;
    button.setAttribute("aria-expanded", "true");
    adder.querySelector("input").focus();
  });
}
adder.addEventListener("keydown", (event) => {
  if (event.key === "Escape") dismiss();
});

// The formats the page's HTML names beyond format.js's: a pool by its name, a device's status, and how long
// an offline device stays: "the last 7 days", or "the last day".
const formats = (data) => ({
  pool: (id) => data.pools.find((p) => p.pool === id)?.name || id,
  device: (d) => f.status(d.status, d.last_seen_at),
  lastDays: (n) => (n === 1 ? "day" : `${n} days`),
});

// The name the fleet switcher shows: its address cut to the first 6 and last 4 characters, as the stats page
// shows a fleet to everyone, marked "private" for a private fleet, since an address's open and private fleets
// share it; the handle's first 6 characters for a fleet recorded before addresses were.
function label(resource, fleet) {
  const a = resource.address;
  const name = a ? f.listedAddress(a) : fleet.slice(0, 6);
  return resource.private ? `${name} · private` : name;
}

// Shared links stay outside the saved list until the visitor explicitly saves them.
function head(resource, fleet) {
  const saved = store.saved(fleet);
  const list = store.fleets();
  byId("fleets").hidden = list.length < (saved ? 2 : 1);
  const select = byId("fleets").querySelector("select");
  select.replaceChildren();
  if (!saved) select.add(new Option(label(resource, fleet), fleet));
  for (const entry of list) select.add(new Option(entry.label || entry.handle.slice(0, 6), entry.handle));
  select.value = fleet;
  select.onchange = () => location.assign("/fleet.html#" + select.value);
  bind(byId("fleet-title"), { saved });
  bind(byId("fleet-head"), { ...resource, saved });
  byId("address").setAttribute("aria-expanded", "false");
  byId("address").setAttribute("aria-label", "Show full address " + f.shortAddress(resource.address || ""));
  myFleet();
}

async function open(fleet) {
  const resource = await api.get(`/fleets/${fleet}`);
  // A saved fleet gets its label, in its place in the list; one opened from a link is shown, not saved.
  store.labelFleet(fleet, label(resource, fleet));

  // The resource, then each stream event: the same figures, without the fleet's handle and address. The
  // devices this browser forgot are left out of the table, and a note under it says how many. A row that
  // several connections share says so.
  const live = document.getElementById("live");
  let latest = resource;
  let setup;
  const drawDetails = () => details(latest.pools.map((p) => readings(p)), latest.chain, setup);
  const draw = (data) => {
    latest = data;
    const saved = store.saved(fleet);
    const names = formats(data);
    const devices = data.devices
      .filter((device) => !store.forgotten(device.handle, device))
      .map((device) => ({
        ...device,
        name: device.name || "(no name)",
        meta: [device.miner, names.pool(device.pool), ...device.transports].filter(Boolean).join(" · "),
        shared: device.connections > 1 ? `${device.connections} devices share this username` : null,
        filling: device.connections > 0 ? f.filling(device.hash_rate) : null,
      }));
    const hidden = data.devices.length - devices.length;
    const forgotten = hidden === 0 ? null : hidden === 1 ? "1 forgotten device hidden." : `${hidden} forgotten devices hidden.`;
    // The Window column shows only when a listed device has a window: a solo-only fleet never has one.
    const windows = devices.some((device) => device.window);
    const pools = data.pools.map((p) => ({
      ...readings(p, data.devices.filter((d) => d.pool === p.pool)),
      health: p.online === p.total ? "online" : p.online ? "idle" : "offline",
    }));
    const single = data.devices.length === 1 && devices.length
      ? { ...devices[0], suffix: deviceSuffix(devices[0]) }
      : null;
    bind(live, {
      ...data, pools, devices, listed: data.devices, forgotten, windows, single, long: devices.length > 3,
      hasDay: pools.some((p) => p.hasDay),
      hasLast: pools.some((p) => p.hasLast),
    }, names);
    drawDetails();
    for (const device of data.devices) {
      if (device.name) store.set(store.NAME + device.handle, device.name);
      if (saved && !store.get(store.FLEET_OF + device.handle)) store.set(store.FLEET_OF + device.handle, fleet);
    }
  };
  // "Show" remembers the hidden devices again.
  document.getElementById("show-forgotten").addEventListener("click", () => {
    for (const device of latest.devices) store.remove(store.FORGOTTEN + device.handle);
    draw(latest);
  });
  // Back from a worker page can show this page from the browser's cache, without running this script again.
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) {
      head(resource, fleet);
      draw(latest);
    }
  });
  head(resource, fleet);
  bind(document.getElementById("open-fleet"), resource);
  draw(resource);
  state(page, "ready");
  api.poolOnce().then((pool) => {
    setup = pool;
    drawDetails();
  }).catch(() => {});

  byId("address").onclick = (event) => {
    const button = event.currentTarget;
    const expand = button.getAttribute("aria-expanded") !== "true";
    button.setAttribute("aria-expanded", String(expand));
    button.setAttribute("aria-label", expand ? "Shorten address " + resource.address
      : "Show full address " + f.shortAddress(resource.address));
    button.querySelector("code").textContent = expand ? resource.address : f.shortAddress(resource.address);
  };

  let undo;
  const confirm = byId("confirm");
  const forget = byId("forget");
  function update() {
    confirm.hidden = true;
    forget.setAttribute("aria-expanded", "false");
    byId("removed").hidden = !undo;
    head(resource, fleet);
    draw(latest);
    (undo ? byId("undo") : forget).focus();
  }
  byId("save").onclick = () => {
    store.addFleet(fleet, label(resource, fleet));
    undo = null;
    update();
  };
  forget.onclick = () => {
    dismiss();
    confirm.hidden = false;
    forget.setAttribute("aria-expanded", "true");
    byId("cancel").focus();
  };
  byId("cancel").onclick = update;
  byId("remove").onclick = () => {
    undo = store.removeFleet(fleet);
    update();
  };
  byId("undo").onclick = () => {
    undo?.();
    undo = null;
    update();
  };

  attachChart(document.getElementById("chart"), `/fleets/${fleet}/series`);
  attachBlocks(document.getElementById("blocks"), `/fleets/${fleet}/blocks`, { address: resource.address });
  api.stream(`/fleets/${fleet}/events`, "fleet", draw, stale);
}

// One saved fleet's figures for the summary, from its fleet resource: its workers online and its 10-minute
// hashrate, summed over its pools as the engine sums workers' (still filling while every pool's is), and the
// best of its pools' best shares. A fleet with no worker online is greyed.
function figures(resource) {
  const pools = resource.pools;
  const online = pools.reduce((sum, p) => sum + p.online, 0);
  const total = pools.reduce((sum, p) => sum + p.total, 0);
  const windows = pools.map((p) => p.hash_rate["10m"]);
  const best = (field) => pools.reduce((high, pool) => Math.max(high, pool[field] || 0), 0) || null;
  return {
    workers: !total ? "No recent workers" : `${online} of ${total} online`,
    hash_rate: pools.length
      ? {
          hash_rate: windows.reduce((sum, w) => sum + w.hash_rate, 0),
          estimating: windows.every((w) => w.estimating),
          shares: windows.reduce((sum, w) => sum + w.shares, 0),
        }
      : null,
    best_share: best("best_share"),
    best_share_24h: best("best_share_24h"),
    hasDay: pools.some((p) => "best_share_24h" in p),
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
    const fleets = store.fleets().map((entry) => ({
      handle: entry.handle,
      label: entry.label || entry.handle.slice(0, 6),
      workers: null,
      hash_rate: null,
      best_share: null,
      status: null,
      ...read.get(entry.handle),
    }));
    const hasDay = fleets.some((entry) => entry.hasDay);
    bind(byId("list"), { fleets: fleets.map((entry) => ({ ...entry, hasDay })), hasDay });
  };
  let refreshing = false;
  const refresh = async () => {
    if (refreshing) return;
    refreshing = true;
    const saved = store.fleets();
    const answers = await Promise.allSettled(saved.map((entry) => api.get(`/fleets/${entry.handle}`)));
    refreshing = false;
    answers.forEach((answer, i) => {
      const fleet = saved[i].handle;
      if (answer.status === "fulfilled") {
        read.set(fleet, figures(answer.value));
        store.labelFleet(fleet, label(answer.value, fleet));
      } else if (answer.reason instanceof api.ApiError && answer.reason.code === "not_found") {
        read.set(fleet, { workers: "Not found", status: "offline" });
      } else {
        const previous = read.get(fleet);
        read.set(fleet, previous?.hash_rate !== undefined
          ? { ...previous, stale: true }
          : { workers: "Unavailable", status: "offline" });
      }
    });
    draw();
  };
  draw();
  state(page, "fleets");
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
