// The username lookup, partials/lookup.html, on the overview and the fleet page: a full username opens its
// address's fleet, the private one with its fleet password. Both go to the pool by POST, never in a URL. A
// refusal shows the answer the partial words for its code, or the one for an unreachable pool.

import * as api from "./api.js";
import { bind } from "./bind.js";
import * as store from "./store.js";

export function attachLookup() {
  const form = document.getElementById("lookup-form");
  const button = form.querySelector("button");
  const answer = document.getElementById("lookup-answer");
  let attempt = 0;
  form.addEventListener("reset", () => {
    // Dismissal cancels navigation even if a lookup finishes in the background.
    attempt++;
    button.disabled = false;
  });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const current = ++attempt;
    button.disabled = true;
    bind(answer, {});
    try {
      const { fleet } = await api.lookup(form.elements.username.value.trim(), form.elements.password.value);
      // A lookup saves the fleet it opens first, beside any saved before, and leaves a saved one in its place; a
      // fleet opened from a link saves nothing. On the fleet page that already shows it, the page loads again,
      // since the address does not change.
      if (current !== attempt) return;
      store.addFleet(fleet);
      if (location.hash === `#${fleet}`) location.reload();
      else location.assign(`/fleet.html#${fleet}`);
    } catch (e) {
      if (current !== attempt) return;
      const worded = answer.querySelector(`[data-if="${CSS.escape(e.code)}"]`);
      bind(answer, { ...e.body, [worded ? e.code : "unreachable"]: true });
      button.disabled = false;
    }
  });
}
