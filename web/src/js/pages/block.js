// The block page, block.html: reads the block its address names, as /block.html#<hash>, and fills the page
// from the block resource, read again when the chain tip moves, since its status and confirmations follow the
// chain. A block whose record retention removed answers `expired`.

import * as api from "../api.js";
import { bind, state } from "../bind.js";
import "../common.js";

const page = document.querySelector("main");

// The hash in the fragment: 64 lower-case hex digits, or none.
function hash() {
  const match = /^#([0-9a-f]{64})$/.exec(location.hash);
  return match ? match[1] : null;
}

async function show(block) {
  const [resource, name] = await Promise.all([api.get(`/blocks/${block}`), api.poolNames()]);
  bind(document.getElementById("block"), resource, { pool: name });
  state(page, "ready");
}

window.addEventListener("hashchange", () => location.reload());
const block = hash();
if (!block) state(page, "not-found");
else {
  const states = new Map([
    ["not_found", "not-found"],
    ["expired", "expired"],
  ]);
  const load = () =>
    show(block).catch((e) => state(page, (e instanceof api.ApiError && states.get(e.code)) || "failed"));
  document.addEventListener("haysher:tip", load);
  load();
}
