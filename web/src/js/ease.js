// Eases a hashrate's figure from the number it showed last to the new one, so the 1-minute figure slides as
// shares enter and leave its minute rather than jumping. bind.js calls it for an element marked data-ease. The
// last number is kept by the element's key, not on the element, as a data-each list makes new elements on each
// event: the fleet page's pool cards are rebuilt on every one.

const DURATION = 800;
const still = window.matchMedia("(prefers-reduced-motion: reduce)");
const shown = new Map();

// Writes `rate`, a rate object, into `element` as `format` writes it, easing its hash_rate from the number `key`
// showed last. "–", a first figure, and a reader who asks for reduced motion get the figure at once.
export function ease(element, key, rate, format) {
  const held = shown.get(key);
  if (held) cancelAnimationFrame(held.frame);
  const text = format(rate);
  const target = rate.hash_rate;
  if (text === "–" || !held || held.number === null || held.number === target || still.matches) {
    element.textContent = text;
    shown.set(key, { number: text === "–" ? null : target, frame: 0 });
    return;
  }
  const from = held.number;
  const entry = { number: from, frame: 0 };
  shown.set(key, entry);
  element.textContent = format({ ...rate, hash_rate: from });
  const begun = performance.now();
  const step = (now) => {
    const done = Math.min(1, (now - begun) / DURATION);
    // Ease-out: quick at first, settling on the new figure.
    entry.number = from + (target - from) * (1 - (1 - done) ** 3);
    element.textContent = format({ ...rate, hash_rate: entry.number });
    entry.frame = done < 1 ? requestAnimationFrame(step) : 0;
  };
  entry.frame = requestAnimationFrame(step);
}
