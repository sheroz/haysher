// The stats page, stats.html: fills the page from the group's stats resource, or the pool's without a group, and
// its Round card's regions from the group resource, and reads them again every 30 s. While the stats list countries, the footer carries the credit each country
// database's licence asks for: DB-IP's or MaxMind's, and none for a database of another source.

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import "../common.js";
import { local } from "../format.js";

const REFRESH_MS = 30_000;
const page = document.querySelector("main");

// Each row with its place on its list, 1 for the first.
const ranked = (rows) => rows.map((row, i) => ({ ...row, rank: i + 1 }));

// Each best-share row with its pool's name: this pool's for its own rows, the instance's for a group row from
// another instance.
const named = (rows, name) =>
  rows.map((row) => ({ ...row, pool_label: !row.instance || row.instance.this ? name(row.pool) : row.pool_name }));

// Each region of the group with the tooltip of its round's start: the date, and the block that started it.
const titled = (members) =>
  members.map((member) => ({
    ...member,
    started_title:
      member.round && member.round.started_at
        ? local(member.round.started_at) + (member.round.since_block ? `, block ${member.round.since_block}` : "")
        : null,
  }));

// `group` says the stats are the group's: their rows then carry their instances, named while the group names
// its instances. `totals` is the group resource, whose members the Round card lists, or null.
const view = (stats, group, totals, name) => ({
  ...stats,
  group,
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
  const [[stats, group], totals, name] = await Promise.all([read(), readGroup(), api.poolNames()]);
  bind(document.querySelector("[data-state=ready]"), view(stats, group, group ? totals : null, name));
  const sources = group ? stats.country_sources || [] : [stats.country_source];
  for (const source of ["dbip", "maxmind"]) {
    document.getElementById(`geo-credit-${source}`).hidden = !sources.includes(source);
  }
  state(page, "ready");
}

// A failed refresh keeps the last stats on screen.
show()
  .then(() => setInterval(() => show().catch(() => {}), REFRESH_MS))
  .catch(() => state(page, "failed"));
