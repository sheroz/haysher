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
import { copyCode } from "../copy.js";
import * as f from "../format.js";
import { readings, details, deviceSuffix, stale } from "../monitor.js";
import { attachLookup } from "../lookup.js";
import * as store from "../store.js";

const page = document.querySelector("main");

const byId = (id) => document.getElementById(id);
const adder = byId("add-fleet");
const close = byId("close-lookup");
const more = byId("fleet-more");
const moreButton = byId("fleet-more-open");
const actions = byId("fleet-more-actions");
const addressButton = byId("address");
const showAddress = byId("show-address");
const addressPanel = byId("fleet-address");
const addressCode = addressPanel.querySelector("code");
const addressStatus = byId("address-status");
const confirm = byId("confirm");
const compactFleetLabel = matchMedia("(width < 550px)");

function closeMore() {
  actions.hidden = true;
  moreButton.setAttribute("aria-expanded", "false");
}

function revealAddress(expanded) {
  addressPanel.hidden = !expanded;
  addressButton.setAttribute("aria-expanded", String(expanded));
  showAddress.setAttribute("aria-expanded", String(expanded));
  showAddress.textContent = expanded ? "Hide full address" : "Show full address";
}

function focusAddressTrigger() {
  (addressButton.hidden ? moreButton : addressButton).focus();
}

moreButton.onclick = () => {
  if (!actions.hidden) return closeMore();
  dismiss();
  confirm.hidden = true;
  addressStatus.textContent = "";
  actions.hidden = false;
  moreButton.setAttribute("aria-expanded", "true");
  moreButton.focus();
};
more.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || actions.hidden) return;
  event.preventDefault();
  closeMore();
  moreButton.focus();
});
more.addEventListener("focusout", (event) => {
  // A tap can blur the trigger without focusing the tapped button. Let its click run.
  if (event.relatedTarget && !more.contains(event.relatedTarget)) closeMore();
});
document.addEventListener("click", (event) => {
  if (!more.contains(event.target)) closeMore();
});

addressButton.onclick = () => {
  revealAddress(addressPanel.hidden);
  if (!addressPanel.hidden) addressCode.focus();
};
showAddress.onclick = () => {
  revealAddress(addressPanel.hidden);
  closeMore();
  if (addressPanel.hidden) moreButton.focus();
  else addressCode.focus();
};
byId("hide-address").onclick = () => {
  revealAddress(false);
  addressStatus.textContent = "";
  focusAddressTrigger();
};
byId("copy-address").onclick = async () => {
  closeMore();
  moreButton.focus();
  const result = await copyCode(addressCode, () => {
    revealAddress(true);
    addressCode.focus();
  });
  addressStatus.textContent = result === "Copied" ? "Address copied." : "Address selected for copying.";
};

let opener;
function dismiss(restoreFocus = true) {
  if (!opener) return;
  adder.hidden = true;
  adder.querySelector("form").reset();
  bind(byId("lookup-answer"), {});
  opener.setAttribute("aria-expanded", "false");
  if (restoreFocus) opener.focus();
  opener = null;
}
close.addEventListener("click", () => dismiss());
for (const [id, toolbar] of [["add-from-list", "fleet-list-head"], ["add-fleet-open", "fleet-head"]]) {
  const button = byId(id);
  button.addEventListener("click", () => {
    if (!adder.hidden) return dismiss();
    opener = button;
    confirm.hidden = true;
    closeMore();
    revealAddress(false);
    addressStatus.textContent = "";
    byId(toolbar).after(adder);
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
function label(resource, fleet, format = f.listedAddress) {
  const a = resource.address;
  const name = a ? format(a) : fleet.slice(0, 6);
  return resource.private ? `${name} · private` : name;
}

// Shared links stay outside the saved list until the visitor explicitly saves them.
function head(resource, fleet) {
  const saved = store.saved(fleet);
  const list = store.fleets();
  const switchable = list.length >= (saved ? 2 : 1);
  const address = resource.address;
  bind(byId("fleet-head"), {
    saved, switchable, address, addressAndSaved: address && saved, hasActions: address || saved,
    singleAddress: !switchable && address ? label(resource, fleet, f.shortAddress) : null,
  });
  addressButton.setAttribute("aria-label", `Full address for ${label(resource, fleet, f.shortAddress)}`);
  const select = byId("fleets").querySelector("select");
  select.replaceChildren();
  if (!saved) select.add(new Option(label(resource, fleet), fleet));
  for (const entry of list) select.add(new Option(entry.label || entry.handle.slice(0, 6), entry.handle));
  const options = Array.from(select.options);
  const labels = options.map((option) => option.text);
  options.forEach((option, i) => {
    const duplicates = options.filter((_, j) => labels[i] === labels[j]);
    const suffix = duplicates.length > 1 ? " · " + option.value.slice(-4) : "";
    const name = option.value === fleet
      ? label(resource, fleet, compactFleetLabel.matches ? f.listedAddress : f.shortAddress)
      : labels[i];
    const tail = duplicates.filter((other) => other.value.slice(-4) === option.value.slice(-4));
    option.text = name + (tail.length > 1 ? " · " + option.value : suffix);
  });
  select.value = fleet;
  select.onchange = () => location.assign("/fleet.html#" + select.value);
  myFleet();
}

async function open(fleet) {
  const resource = await api.get(`/fleets/${fleet}`);
  addressCode.textContent = resource.address || "";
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
      closeMore();
      revealAddress(false);
      head(resource, fleet);
      draw(latest);
    }
  });
  head(resource, fleet);
  compactFleetLabel.addEventListener("change", () => head(resource, fleet));
  bind(document.getElementById("open-fleet"), resource);
  draw(resource);
  state(page, "ready");
  api.poolOnce().then((pool) => {
    setup = pool;
    drawDetails();
  }).catch(() => {});

  let undo;
  function update() {
    confirm.hidden = true;
    byId("removed").hidden = !undo;
    head(resource, fleet);
    draw(latest);
    (undo ? byId("undo") : moreButton).focus();
  }
  byId("save").onclick = () => {
    store.addFleet(fleet, label(resource, fleet));
    undo = null;
    update();
  };
  byId("forget").onclick = () => {
    closeMore();
    dismiss(false);
    revealAddress(false);
    confirm.hidden = false;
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
