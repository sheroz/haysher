// The overview, index.html: fills the page from the pool resource and runs the username lookup (lookup.js).

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import { payoutTerms } from "../common.js";
import "../copy.js";
import * as f from "../format.js";
import { attachLookup } from "../lookup.js";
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

async function open() {
  const pool = await api.poolOnce();
  bind(document.querySelector("[data-state=ready]"), view(pool), formats);
  state(page, "ready");
  // Once this browser saved a fleet, the lookup goes below the setup cards, where a site keeps them: the
  // header's "My fleet" opens it.
  if (store.fleets().length) document.querySelector("section[data-each=pools]")?.after(document.getElementById("lookup"));
  // A link to one of the page's cards, such as /#miner-settings, found it hidden until the pool answered.
  document.getElementById(location.hash.slice(1))?.scrollIntoView();
  attachLookup();
}

open().catch(() => state(page, "failed"));
