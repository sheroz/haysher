// What this browser keeps (API reference section 3): the saved fleets for "My fleet", each by its handle and
// shortened address, device names and fleets by handle, the devices forgotten, the chart range, the stats page's
// tab, and the theme. The pool never names "your" fleet. Storage that fails or is empty only loses the convenience;
// every page still works.

// The saved fleets: a JSON list of { handle, label }, the most recently saved first.
export const FLEETS = "haysher.fleets";
// The one fleet an earlier version saved, read once into the list.
const FLEET = "haysher.fleet";
export const NAME = "haysher.name.";
// By handle: the handle of the fleet each device was listed in on the fleet page.
export const FLEET_OF = "haysher.fleet-of.";
// By handle: each forgotten device's last-seen time, in Unix seconds, when it was forgotten.
export const FORGOTTEN = "haysher.forgotten.";
export const RANGE = "haysher.range";
// The stats page's Best shares tab.
export const BEST = "haysher.best";
export const THEME = "haysher.theme";

// A lookup saves at most this many fleets; one more drops the one saved longest ago.
const MAX_FLEETS = 10;
const HANDLE = /^[a-z2-7]{16}$/;

// The saved fleets, the most recently saved first. A label is the shortened address the fleet page set, or
// null before the page has opened the fleet. An entry that is not a fleet handle is dropped.
export function fleets() {
  let list = null;
  try {
    list = JSON.parse(get(FLEETS));
  } catch (e) {
    // Not a list: none saved.
  }
  if (!Array.isArray(list)) {
    const old = get(FLEET);
    list = old && HANDLE.test(old) ? [{ handle: old, label: null }] : [];
    if (old !== null) {
      saveFleets(list);
      remove(FLEET);
    }
  }
  return list
    .filter((entry) => entry && typeof entry.handle === "string" && HANDLE.test(entry.handle))
    .map((entry) => ({ handle: entry.handle, label: typeof entry.label === "string" ? entry.label : null }));
}

function saveFleets(list) {
  set(FLEETS, JSON.stringify(list.slice(0, MAX_FLEETS)));
}

export const saved = (handle) => fleets().some((entry) => entry.handle === handle);

// Saves `handle` first. A fleet saved already keeps its place, and its label unless `label` gives one, so the
// saved list keeps its order.
export function addFleet(handle, label = null) {
  const list = fleets();
  const held = list.find((entry) => entry.handle === handle);
  if (held) labelFleet(handle, label ?? held.label);
  else saveFleets([{ handle, label }, ...list]);
}

// Sets a saved `handle`'s label in place; a fleet not saved stays unsaved.
export function labelFleet(handle, label) {
  if (saved(handle)) saveFleets(fleets().map((entry) => (entry.handle === handle ? { handle, label } : entry)));
}

export function removeFleet(handle) {
  const list = fleets();
  const index = list.findIndex((entry) => entry.handle === handle);
  if (index < 0) return null;
  const [entry] = list.splice(index, 1);
  saveFleets(list);
  const links = [];
  try {
    for (const key of Object.keys(window.localStorage)) {
      if (key.startsWith(FLEET_OF) && get(key) === handle) {
        links.push(key);
        remove(key);
      }
    }
  } catch {
    // Storage may be blocked.
  }
  // Only this page retains the undo action. A different tab may have changed the list since.
  return () => {
    const current = fleets();
    if (!saved(handle)) {
      current.splice(index, 0, entry);
      saveFleets(current);
    }
    for (const key of links) if (!get(key)) set(key, handle);
  };
}

// Only link to a saved fleet in this browser. A worker link opened elsewhere names no fleet.
export function fleetOf(device) {
  const handle = get(FLEET_OF + device);
  const entry = fleets().find((saved) => saved.handle === handle);
  return entry ? { handle, label: entry.label || handle.slice(0, 6) } : null;
}

// Whether `device`, a fleet or worker resource's live values, stays off its fleet page: it was forgotten here
// and is still offline. Seen connected, or last seen more than 10 minutes after it was forgotten, it is
// remembered again. The slack is for its last-seen time, which moves to the end of its last rollup period
// when the pool's telemetry lets it go.
const FORGET_SLACK = 600;
export function forgotten(handle, device) {
  const at = Number(get(FORGOTTEN + handle));
  if (!at) return false;
  if (device.status === "offline" && device.last_seen_at <= at + FORGET_SLACK) return true;
  remove(FORGOTTEN + handle);
  return false;
}

export function get(key) {
  try {
    return window.localStorage.getItem(key);
  } catch (e) {
    return null;
  }
}

export function set(key, value) {
  try {
    window.localStorage.setItem(key, value);
  } catch (e) {
    // Not saved: the page still works.
  }
}

export function remove(key) {
  try {
    window.localStorage.removeItem(key);
  } catch (e) {
    // Nothing to forget.
  }
}
