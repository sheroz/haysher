// The overview, index.html: fills the page from the pool resource and runs the username lookup.

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import { payoutTerms } from "../common.js";
import "../copy.js";
import * as f from "../format.js";
import * as store from "../store.js";

const page = document.querySelector("main");

// Which of a pool's payout rules index.html shows: its finder's whole reward, its miners' by work, or both,
// with a finder part each device picks, or one part for all.
function rule(p) {
  if (p.kind === "solo" || p.kind === "pooled") return p.kind;
  return p.personal ? "personal" : "fixed";
}

const view = (pool) => ({
  ...pool,
  pools: pool.pools.map((p) => ({ ...p, rule: rule(p) })),
  payout_terms: payoutTerms(pool),
  // The authority key card only where a pool serves Stratum V2: a V1-only pool has no key to pin.
  serves_v2: pool.pools.some((p) => p.stratum_v2),
});

// The formats the page's HTML names beyond format.js's: a pool's fees as a list, "0.9% to the operator and
// 0.1% to the developer".
const formats = {
  fees: (fees) =>
    fees
      .map((fee, i) => `${i === 0 ? "" : i === fees.length - 1 ? " and " : ", "}${f.portion(fee.portion)} to the ${fee.name}`)
      .join(""),
};

// The lookup: a full username opens its address's fleet, the private one with its fleet password. Both go to the
// pool by POST, never in a URL. A refusal
// shows the answer index.html words for its code, or the one for an unreachable pool.
function lookup() {
  const form = document.getElementById("lookup-form");
  const button = form.querySelector("button");
  const answer = document.getElementById("lookup-answer");
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    button.disabled = true;
    bind(answer, {});
    try {
      const { fleet } = await api.lookup(form.elements.username.value.trim(), form.elements.password.value);
      // A lookup saves the fleet it opens first, beside any saved before, and leaves a saved one in its place; a
      // fleet opened from a link saves nothing.
      store.addFleet(fleet);
      location.assign(`/fleet.html#${fleet}`);
    } catch (e) {
      const worded = answer.querySelector(`[data-if="${CSS.escape(e.code)}"]`);
      bind(answer, { ...e.body, [worded ? e.code : "unreachable"]: true });
      button.disabled = false;
    }
  });
}

async function open() {
  const pool = await api.poolOnce();
  bind(document.querySelector("[data-state=ready]"), view(pool), formats);
  state(page, "ready");
  // A link to one of the page's cards, such as /#miner-settings, found it hidden until the pool answered.
  document.getElementById(location.hash.slice(1))?.scrollIntoView();
  lookup();
}

open().catch(() => state(page, "failed"));
