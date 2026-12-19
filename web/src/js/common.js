// What every page shares, run as each page loads it: the header's theme button, "My fleet" and Balance links,
// the health notice, and the footer. Links are plain links, so each page is a fresh load and a page's streams close
// as it is left.

import * as api from "./api.js";
import { bind } from "./bind.js";
import * as store from "./store.js";

// A worker or fleet handle, 16 lower-case base32 characters, as the fragment of a page's address carries it:
// /fleet.html#<handle>. A fragment never leaves the browser, so the host serving the page never learns it.
export function handle() {
  const match = /^#([a-z2-7]{16})$/.exec(location.hash);
  return match ? match[1] : null;
}

// A link to another fleet or worker changes only the fragment, which loads no page, so the page loads again
// for it: its figures and streams are for one handle. A link to a part of the page, such as "see Blocks",
// scrolls to it instead and leaves the fragment to the handle: as "#blocks", the page would load again for no
// fleet.
export function reloadOnHandleChange() {
  document.getElementById("my-fleet").setAttribute("aria-current", "page");
  window.addEventListener("hashchange", () => location.reload());
  document.addEventListener("click", (event) => {
    const link = event.target.closest('a[href^="#"]');
    const target = link && document.getElementById(link.getAttribute("href").slice(1));
    if (!target) return;
    event.preventDefault();
    target.scrollIntoView();
  });
}

// The header's theme button: dark, the default, then light, then auto, which follows the system. theme.js
// applies the saved choice on load; a change redraws whatever reads the colours, such as the chart.
const THEMES = { dark: "Dark", light: "Light", auto: "Auto" };
function theme() {
  const button = document.getElementById("theme");
  const root = document.documentElement;
  const current = () => root.dataset.theme || "dark";
  const show = () => {
    for (const icon of button.querySelectorAll("[data-theme-icon]")) {
      icon.toggleAttribute("hidden", icon.dataset.themeIcon !== current());
    }
    button.setAttribute("aria-label", `Theme: ${THEMES[current()]}`);
    button.title = `Theme: ${THEMES[current()]}. Switch between dark, light, and auto`;
  };
  button.addEventListener("click", () => {
    const names = Object.keys(THEMES);
    const next = names[(names.indexOf(current()) + 1) % names.length];
    if (next === "dark") {
      delete root.dataset.theme;
      store.remove(store.THEME);
    } else {
      root.dataset.theme = next;
      store.set(store.THEME, next);
    }
    show();
    document.dispatchEvent(new Event("haysher:theme"));
  });
  window.matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => {
    if (current() === "auto") document.dispatchEvent(new Event("haysher:theme"));
  });
  button.hidden = false;
  show();
}

// The header's "My fleet" link, shown once this browser saved a fleet. The fleet page opens the summary of the
// saved fleets when there are two or more, and the one fleet when there is one.
export function myFleet() {
  document.getElementById("my-fleet").hidden = store.fleets().length === 0;
}

// Whether the pool resource has payout terms: some pool shares its blocks, so has a PPLNS window, or payouts
// run, so balances left from such a pool still show their terms. The overview's Payouts card and the header's
// Balance link both follow it.
export const payoutTerms = (pool) => pool.pools.some((p) => p.window !== null) || Boolean(pool.payouts);

// The health notice and the block tables follow the health check. Every 30 s it says whether miners get work,
// which shows the outage warning or clears it, and the tip that work builds on, whose change refreshes the block
// tables. A block the node refuses leaves the tip where it was, so the tables also refresh every 10 minutes.
// One failed read changes nothing, so a single slow request does not flicker; after two in a row the notice says
// the pool's status is unknown, with the time of the last check that answered, rather than keep a state it can
// no longer vouch for.
const HEALTH_EVERY_MS = 30_000;
const BLOCKS_FALLBACK_MS = 10 * 60_000;
const UNKNOWN_AFTER_FAILURES = 2;
function health() {
  const box = document.getElementById("health-notice");
  // Shows the notice the template `name` holds, filled from `data`, or none.
  const notice = (name, data = {}) => {
    const templates = box.querySelectorAll(":scope > template");
    const template = name && box.querySelector(`:scope > template[data-notice="${name}"]`);
    box.replaceChildren(...templates, ...(template ? [template.content.cloneNode(true)] : []));
    if (template) bind(box, data);
  };
  let tip = null;
  let refreshed = Date.now();
  let failures = 0;
  let checkedAt = null;
  const refreshBlocks = () => {
    refreshed = Date.now();
    document.dispatchEvent(new Event("haysher:tip"));
  };
  const poll = () =>
    api
      .health()
      .then((health) => {
        failures = 0;
        checkedAt = Math.floor(Date.now() / 1000);
        notice(health.checks.work ? null : "outage");
        if (health.tip_height !== null) {
          if (tip !== null && health.tip_height !== tip) refreshBlocks();
          tip = health.tip_height;
        }
      })
      // Unreachable: the tables keep what they show, and the notice too until the second failure in a row.
      .catch(() => {
        failures += 1;
        if (failures === UNKNOWN_AFTER_FAILURES) notice("unknown", { checked_at: checkedAt });
      })
      .finally(() => {
        if (Date.now() - refreshed >= BLOCKS_FALLBACK_MS) refreshBlocks();
      });
  poll();
  setInterval(poll, HEALTH_EVERY_MS);
}

// The footer names the pool's network and version, and the header shows Balance where the pool has payout
// terms: a solo pool holds no balance.
function footer() {
  api
    .poolOnce()
    .then((pool) => {
      bind(document.getElementById("footer"), pool);
      document.getElementById("balance-link").hidden = !payoutTerms(pool);
    })
    .catch(() => {});
}

theme();
myFleet();
health();
footer();
