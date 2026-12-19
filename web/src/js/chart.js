// The hash-rate chart: drawn by uPlot from a series resource (API reference section 2.7) over the range its
// tabs pick, with refused shares on an axis of their own, and fetched again just after each bucket ends,
// since the series only changes then.

import * as api from "./api.js";
import * as store from "./store.js";

const HEIGHT = 200;
const PREFIXES = ["", "k", "M", "G", "T", "P", "E", "Z"];

function si(value) {
  if (value === 0) return "0 ";
  let prefix = 0;
  while (value >= 1000 && prefix < PREFIXES.length - 1) {
    value /= 1000;
    prefix += 1;
  }
  // Trailing zeros go only after a decimal point: 800 stays 800, 1.50 becomes 1.5.
  let text = value.toPrecision(3);
  if (text.includes(".")) text = text.replace(/\.?0+$/, "");
  return `${text} ${PREFIXES[prefix]}`;
}

// The lines a response holds: a worker's series, or a fleet's per pool, each named as its pool.
function lines(json) {
  if (json.start) return [["Hashrate", json]];
  return json.pools.filter((series) => series.start.length > 0).map((series) => [series.name, series]);
}

// The lines on one time axis from the first bucket any of them has, with a zero for each later bucket that had
// no row, and the refused shares of them all. Starting at the first data, a device three days old does not draw
// 27 days of zero on the 30-day chart. Empty series are handled before building the time axis.
function points(sets) {
  const { until, period } = sets[0][1];
  const first = Math.min(...sets.map(([, series]) => series.start[0]));
  const time = [];
  for (let t = first; t < until; t += period) time.push(t);
  const index = new Map(time.map((t, i) => [t, i]));
  const refused = time.map(() => 0);
  const rates = sets.map(([, series]) => {
    const rate = time.map(() => 0);
    series.start.forEach((t, i) => {
      rate[index.get(t)] = series.hash_rate[i];
      refused[index.get(t)] += series.rejected[i];
    });
    return rate;
  });
  return [time, ...rates, refused];
}

// The buckets merged so each point keeps a few pixels: a day at one a minute crowds 1,440 points into a band.
// A merged bucket is the shortest step below that does, aligned on the clock so a refresh does not shift it;
// its rates are the means of its buckets', which is the rate over it, its refused shares their sum.
const STEPS = [1, 2, 5, 10, 15, 30, 60, 120, 180, 360, 720, 1440].map((minutes) => minutes * 60);
const PIXELS = 3;
function merge(data, period, width) {
  const time = data[0];
  const need = (time.length * period * PIXELS) / Math.max(width, 1);
  const step = STEPS.find((s) => s >= need && s % period === 0) || Math.ceil(need / period) * period;
  if (step <= period) return data;
  const merged = data.map(() => []);
  const counts = [];
  time.forEach((t, i) => {
    const start = t - (t % step);
    if (merged[0][merged[0].length - 1] !== start) {
      merged.forEach((column, c) => column.push(c === 0 ? start : 0));
      counts.push(0);
    }
    const j = counts.length - 1;
    counts[j] += 1;
    for (let c = 1; c < data.length; c++) merged[c][j] += data[c][i];
  });
  for (let c = 1; c < data.length - 1; c++) merged[c] = merged[c].map((sum, j) => sum / counts[j]);
  // Keep partial end buckets. Even a single refusal at either edge must remain inspectable.
  merged[0][0] = time[0];
  return merged;
}

// Each line's trailing mean over a twelfth of the range, which shows its trend through the noise: five
// minutes over an hour, two hours over a day. The first points average what came before them.
function averages(data, since, until) {
  const time = data[0];
  const window = (until - since) / 12;
  return data.slice(1, -1).map((rate) => {
    let from = 0;
    let sum = 0;
    return rate.map((value, i) => {
      sum += value;
      while (time[from] <= time[i] - window) sum -= rate[from++];
      return sum / (i - from + 1);
    });
  });
}

// Draws the series at `path`, such as "/fleets/<handle>/series", in `card`, which holds its markup: buttons
// marked data-range="1h" and so on, aria-pressed="true" on the default, a .plot for uPlot, and a .empty note
// for a series with no history yet.
export function attachChart(card, path) {
  const plotted = card.querySelector(".plot");
  const empty = card.querySelector(".empty");
  const tabs = [...card.querySelectorAll("[data-range]")];
  const ranges = tabs.map((tab) => tab.dataset.range);
  const pressed = tabs.find((tab) => tab.getAttribute("aria-pressed") === "true");
  let range = ranges.includes(store.get(store.RANGE)) ? store.get(store.RANGE) : pressed ? pressed.dataset.range : ranges[0];
  let plot = null;
  let shape = null;
  let timer = null;
  let last = null;
  let generation = 0;
  const error = card.querySelector(".error");
  const total = card.querySelector(".refusals");
  const output = card.querySelector("output");

  function clear() {
    plot?.destroy();
    plot = last = shape = null;
    output.textContent = total.textContent = "";
    empty.hidden = error.hidden = true;
  }

  function inspect(i) {
    const index = Math.min(plot.data[0].length - 1, Math.max(0, i));
    plot.setCursor({ left: plot.valToPos(plot.data[0][index], "x"), top: 0 });
  }
  plotted.addEventListener("keydown", (event) => {
    if (!plot || !["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const end = plot.data[0].length - 1;
    const i = plot.cursor.idx ?? end;
    inspect(event.key === "Home" ? 0 : event.key === "End" ? end : i + (event.key === "ArrowLeft" ? -1 : 1));
  });
  plotted.addEventListener("pointerdown", (event) => {
    if (!plot || event.pointerType !== "touch") return;
    const left = event.clientX - plot.over.getBoundingClientRect().left;
    if (left >= 0 && left <= plot.over.clientWidth) inspect(plot.posToIdx(left));
  });

  const press = () => tabs.forEach((tab) => tab.setAttribute("aria-pressed", String(tab.dataset.range === range)));
  press();
  tabs.forEach((tab) =>
    tab.addEventListener("click", () => {
      if (tab.dataset.range === range) return;
      clear();
      range = tab.dataset.range;
      press();
      store.set(store.RANGE, range);
      refresh();
    }),
  );

  function draw(json) {
    last = json;
    if (typeof uPlot === "undefined") return;
    const sets = lines(json);
    const refused = sets.reduce((sum, [, s]) => s.rejected.reduce((n, value) => n + value, sum), 0);
    total.textContent = "Refused in " + range.replace(/([hd])$/, " $1") + " · " + refused.toLocaleString();
    empty.hidden = sets.some(([, s]) => s.start.length);
    if (!empty.hidden) {
      plot?.destroy();
      plot = null;
      output.textContent = "";
      return;
    }
    const merged = merge(points(sets), sets[0][1].period, plotted.clientWidth - 65);
    const { since, until } = sets[0][1];
    const data = [...merged.slice(0, -1), ...averages(merged, since, until), merged.at(-1).map((n) => n || null)];
    output.textContent = "";
    const key = JSON.stringify([data[0].length === 1, ...sets.map(([label]) => label)]);
    if (plot && key === shape) {
      plot.setData(data);
      return;
    }
    if (plot) plot.destroy();
    shape = key;
    const style = getComputedStyle(document.documentElement);
    const colour = (name) => style.getPropertyValue(name).trim();
    // Green is kept for the averages, so no pool's line reads as one.
    const strokes = [colour("--accent"), colour("--fg")];
    // A fleet in more pools than there are colours: each further round of colours draws dashed, then dotted.
    // The averages are all green, so each pool's is told apart by these alone.
    const dashes = [undefined, [6, 4], [2, 3]];
    const span = { "1h": "5 min", "24h": "2 h", "7d": "14 h", "30d": "60 h" }[range];
    const line = (label, i, average) => ({
      label: average ? (sets.length > 1 ? label + " " : "") + span + " average" : label,
      stroke: average ? colour("--good") : strokes[i % strokes.length],
      dash: dashes[(average ? i : Math.floor(i / strokes.length)) % dashes.length],
      width: average ? 2 : 1.25,
      points: { show: data[0].length === 1 },
    });
    const axis = { stroke: colour("--muted"), grid: { stroke: colour("--border") }, ticks: { stroke: colour("--border") } };
    plot = new uPlot(
      {
        width: plotted.clientWidth,
        height: HEIGHT,
        legend: { live: false },
        cursor: { y: false, drag: { x: false, y: false } },
        hooks: {
          setCursor: [(u) => {
            const i = u.cursor.idx;
            if (i == null) {
              output.textContent = "";
              return;
            }
            const labels = u.series.slice(1, -1).map((series, j) => series.label + " " + si(u.data[j + 1][i]) + "H/s");
            const at = new Date(u.data[0][i] * 1000).toLocaleString();
            output.textContent = [at, ...labels, "Refused " + (u.data.at(-1)[i] || 0)].join(" · ");
          }],
        },
        // Both axes start at zero, so a steady rate reads as steady rather than its noise filling the height.
        scales: {
          y: { range: (u, min, max) => uPlot.rangeNum(0, max > 0 ? max : 1, 0.1, true) },
          refused: { range: (u, min, max) => [0, Math.max(1, max)] },
        },
        series: [
          {},
          ...sets.map(([label], i) => line(label, i, false)),
          ...sets.map(([label], i) => line(label, i, true)),
          {
            label: "Refused",
            scale: "refused",
            stroke: colour("--warn"),
            width: 0,
            points: { show: true, size: 6, fill: colour("--warn") },
          },
        ],
        axes: [
          { ...axis, space: (u) => u.width < 500 ? 90 : 75, grid: { show: false } },
          { ...axis, values: (u, splits) => splits.map((v) => si(v) + "H/s"), size: 65 },
          { scale: "refused", show: false },
        ],
      },
      data,
      plotted,
    );
  }

  function schedule(period) {
    const now = Date.now() / 1000;
    const next = (Math.floor(now / period) + 1) * period + 2;
    clearTimeout(timer);
    timer = setTimeout(refresh, (next - now) * 1000);
  }

  function refresh() {
    clearTimeout(timer);
    const request = ++generation;
    api
      .get(`${path}?range=${range}`)
      .then((json) => {
        if (request !== generation) return;
        error.hidden = true;
        draw(json);
        schedule(json.period ?? json.pools[0]?.period ?? 60);
      })
      .catch(() => {
        if (request !== generation) return;
        clear();
        error.hidden = false;
        schedule(60);
      });
  }

  window.addEventListener("resize", () => {
    if (plot && last) {
      plot.setSize({ width: plotted.clientWidth, height: HEIGHT });
      draw(last);
    }
  });
  // uPlot draws on a canvas with the colours read at build time, so a new theme builds it again.
  document.addEventListener("haysher:theme", () => {
    shape = null;
    if (last) draw(last);
  });
  // Drawn once the card is on the page, which gives the plot its width.
  requestAnimationFrame(refresh);
}

