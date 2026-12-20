// The same readings for one worker or a pool of workers. The chart selection never changes them.
import { bind } from "./bind.js";
import * as f from "./format.js";

export function deviceSuffix({ miner, transports }) {
  return [miner, ...transports].filter(Boolean).map((part) => " · " + part).join("");
}

export function readings(values, workers = [values]) {
  const connected = workers.filter((worker) => worker.connections > 0);
  const latest = workers.find((worker) => worker.handle === values.last_share_worker);
  const basis = [["1h", "1 h"], ["10m", "10 min"], ["1m", "1 min"]]
    .find(([key]) => !values.hash_rate[key].estimating);
  return {
    ...values,
    hasLast: "last_share_difficulty" in values,
    hasDay: "best_share_24h" in values,
    sender: workers.length > 1 && latest ? latest.name || "(no name)" : null,
    relative: values.best_share ? values.solo?.best_vs_network : null,
    basis: basis?.[1],
    filling: connected.length ? f.filling(values.hash_rate["10m"]) : null,
  };
}

export function details(pools, chain, setup) {
  const multiple = pools.length > 1;
  const eligible = pools.filter((p) => p.solo).map((p) => ({
    ...p,
    finderPayout: p.solo.finder_payout && setup?.pools.find((pool) => pool.id === p.pool)?.kind === "hybrid",
  }));
  bind(document.getElementById("odds"), { eligible, multiple, chain });
}

export function stale(interrupted) {
  bind(document.getElementById("stale"), { stale: interrupted });
}
