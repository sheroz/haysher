// The stats page, stats.html: fills the page from the group's stats resource, or the pool's without a group, its
// Round card from the pool resource and the group's totals, and its Regions card from the group resource, and
// reads them all again every 30 s. While the stats list countries, the footer carries the credit each country
// database's licence asks for: DB-IP's or MaxMind's, and none for a database of another source.

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import "../common.js";
import { localZone, utc } from "../format.js";
import * as store from "../store.js";

const REFRESH_MS = 30_000;
const page = document.querySelector("main");

// Each row with its place on its list, 1 for the first.
const ranked = (rows) => rows.map((row, i) => ({ ...row, rank: i + 1 }));

// Each best-share row with its pool's name: this pool's for its own rows, the instance's for a group row from
// another instance. A row from an instance that sends no hashrate reads "–".
const named = (rows, name) =>
  rows.map((row) => ({
    ...row,
    hash_rate: row.hash_rate ?? null,
    pool_label: !row.instance || row.instance.this ? name(row.pool) : row.pool_name,
  }));

// The Best shares card's tabs: the list the fragment names, else the one this browser remembers, else this
// round's. A press shows its list and is remembered; the lists themselves are filled on every refresh.
const LISTS = { "#best-round": "round", "#best-24h": "last_24h" };
function tabs() {
  const card = document.getElementById("best-shares");
  const buttons = [...card.querySelectorAll("button[data-list]")];
  const names = buttons.map((button) => button.dataset.list);
  const show = (list) => {
    for (const button of buttons) button.setAttribute("aria-pressed", String(button.dataset.list === list));
    for (const div of card.querySelectorAll("div[data-list]")) div.hidden = div.dataset.list !== list;
  };
  const linked = LISTS[location.hash];
  const remembered = store.get(store.BEST);
  show(linked || (names.includes(remembered) ? remembered : names[0]));
  for (const button of buttons) {
    button.addEventListener("click", () => {
      show(button.dataset.list);
      store.set(store.BEST, button.dataset.list);
    });
  }
}

// Each region of the group with the tooltip of its round's start: the date, and the block that started it.
const titled = (members) =>
  members.map((member) => ({
    ...member,
    started_title:
      member.round && member.round.started_at
        ? `${utc(member.round.started_at)} (${localZone(member.round.started_at)})` +
          (member.round.since_block ? `, block ${member.round.since_block}` : "")
        : null,
  }));

// `group` says the stats are the group's: their rows then carry their instances, named while the group names
// its instances. `pool` is the pool resource, and `totals` the group resource, or null: the Round card shows the
// group's totals in place of each pool's figures, labelled with the pool's name when this instance runs one pool,
// and "All pools" when it runs several, and the Regions card lists the group's members.
const view = (stats, group, pool, totals, name) => ({
  ...stats,
  group,
  pool,
  totals,
  totals_label: pool.pools.length === 1 ? pool.pools[0].name : "All pools",
  // Without public addresses, a row without one is an open fleet's too, not only a private one's. A group row
  // comes from an instance that may set it differently, so the group's rows never say which.
  addresses_hidden: group || !pool.public_addresses,
  regions: group && stats.rounds.some((round) => round.instance.label),
  members: totals && totals.members ? titled(totals.members) : null,
  // This instance's round: the group's rounds list it first.
  round: group ? stats.rounds[0] : stats.round,
  hash_rates: ranked(stats.hash_rates),
  best_shares: {
    round: ranked(named(stats.best_shares.round, name)),
    last_24h: ranked(named(stats.best_shares.last_24h, name)),
  },
  // A miner type's best this round is 0 before one, which reads "–".
  miners: stats.miners.map((row) => ({ ...row, best: row.best > 0 ? row.best : null })),
  // The pool sends countries only with a country database, and an empty list when no worker is connected.
  geo: "countries" in stats,
});

// The group's stats, or the pool's when it is in no group: the group's answer 404 then.
const read = () =>
  api
    .get("/group/stats")
    .then((stats) => [stats, true])
    .catch((e) => {
      if (e.code !== "not_found") throw e;
      return api.get("/stats").then((stats) => [stats, false]);
    });

// The group resource, for its regions: null without a group, which answers 404 not_found then, and the last one
// read when it cannot be read now.
let lastTotals = null;
const readGroup = () =>
  api
    .get("/group")
    .then((totals) => (lastTotals = totals))
    .catch((e) => (e.code === "not_found" ? null : lastTotals));

async function show() {
  const reads = [read(), api.get("/pool"), readGroup(), api.poolNames()];
  const [[stats, group], pool, totals, name] = await Promise.all(reads);
  bind(document.querySelector("[data-state=ready]"), view(stats, group, pool, group ? totals : null, name));
  const sources = group ? stats.country_sources || [] : [stats.country_source];
  for (const source of ["dbip", "maxmind"]) {
    document.getElementById(`geo-credit-${source}`).hidden = !sources.includes(source);
  }
  state(page, "ready");
}

tabs();
// A failed refresh keeps the last stats on screen. A link to a list, such as a fleet page's place on it, found
// the page hidden until the stats came, so the list scrolls into view then.
show()
  .then(() => {
    const target = LISTS[location.hash] ? "best-shares" : location.hash.slice(1);
    if (target) document.getElementById(target)?.scrollIntoView();
    setInterval(() => show().catch(() => {}), REFRESH_MS);
  })
  .catch(() => state(page, "failed"));
