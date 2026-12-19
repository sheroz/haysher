// The same readings for one worker or a pool of workers. The chart selection never changes them.
import { bind } from "./bind.js";
import * as f from "./format.js";

export function readings(values, workers = [values]) {
  const connected = workers.filter((worker) => worker.connections > 0);
  const targets = connected.map((worker) => worker.difficulty).filter(Number.isFinite);
  const low = targets.reduce((a, b) => Math.min(a, b), Infinity);
  const high = targets.reduce((a, b) => Math.max(a, b), -Infinity);
  const range = low < high;
  const latest = workers.find((worker) => worker.handle === values.last_share_worker);
  const basis = [["1h", "1 h"], ["10m", "10 min"], ["1m", "1 min"]]
    .find(([key]) => !values.hash_rate[key].estimating);
  return {
    ...values,
    hasTarget: workers.some((worker) => "difficulty" in worker),
    hasLast: "last_share_difficulty" in values,
    hasDay: "best_share_24h" in values,
    targetLabel: range ? "Assigned range" : "Assigned difficulty",
    target: range ? f.share(low) + "–" + f.share(high) : targets.length ? f.share(low) : null,
    coverage: targets.length < connected.length
      ? targets.length + " of " + connected.length + " reporting"
      : null,
    sender: workers.length > 1 && latest ? latest.name || "(no name)" : null,
    relative: values.best_share ? values.solo?.best_vs_network : null,
    basis: basis?.[1],
    filling: f.filling(values.hash_rate["1m"]),
  };
}

export function details(pools, chain) {
  const multiple = pools.length > 1;
  bind(document.getElementById("rates"), { pools, multiple });
  bind(document.getElementById("odds"), { eligible: pools.filter((p) => p.solo), multiple, chain });
}

export function stale(interrupted) {
  bind(document.getElementById("stale"), { stale: interrupted });
}
