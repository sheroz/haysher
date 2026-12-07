// The blocks table of a page, newest first, read from a blocks resource (API reference sections 2.8 and 2.13)
// and read again when the chain tip moves: common.js fires "haysher:tip" on the document, since block rows
// change only when a block is found or the tip moves.

import * as api from "./api.js";
import { bind } from "./bind.js";
import { listedAddress } from "./format.js";

// A row as the table shows it. A group's row came from an instance: its pool is named as that instance names
// it, and its finder and hash link to that instance's worker and block pages, at its portal's origin, or
// nowhere when it has none. A row of this pool's own lists has no instance. Each link is whole, this page's
// origin for an own row, since data-link takes only an http or https URL. A fleet's row, which carries its
// finder's worker name, names the finder as its username reads, by the fleet's `address` shortened: bc1qw5…f3t4.rig.
function row(block, name, address) {
  const own = !block.instance || block.instance.this;
  const page = own ? location.origin : block.instance.link;
  return {
    ...block,
    pool_label: own ? name(block.pool) : block.pool_name,
    // The finder by its short address where the pool gives one, else by its handle.
    finder_label:
      "finder_name" in block
        ? [address && listedAddress(address), block.finder_name].filter(Boolean).join(".") || "(no name)"
        : block.finder_short_address || block.finder,
    finder_link:
      block.finder && page !== null ? `${page}/worker.html#${encodeURIComponent(block.finder)}` : null,
    block_link: page !== null ? `${page}/block.html#${encodeURIComponent(block.hash)}` : null,
  };
}

// Fills `card`, which holds the blocks table's markup, from the blocks at `path`, such as
// "/fleets/<handle>/blocks", or at `fallback` when `path` answers 404, as the group's blocks do without a group.
// It is filled with `blocks`, `none` when there are none, `group` when they are the group's, `regions` when
// the rows name their instances, and `pool_paid` and `allocated` when a row has that amount, so a solo pool's
// table leaves out two columns it would fill with "–"; or with `failed` when the first read fails. A fleet's
// table passes the fleet's `address`, by which its finders are named. Each element of `also`, such as
// the page's introduction, is filled with the same. A table already filled stays as it is until the next
// refresh.
export function attachBlocks(card, path, { fallback = null, also = [], address = null } = {}) {
  let filled = false;
  const read = () =>
    api
      .get(path)
      .then((resource) => ({ ...resource, group: Boolean(fallback) }))
      .catch((e) => {
        if (!fallback || e.code !== "not_found") throw e;
        return api.get(fallback).then((resource) => ({ ...resource, group: false }));
      });
  const load = async () => {
    try {
      const [{ blocks, group }, name] = await Promise.all([read(), api.poolNames()]);
      const data = {
        blocks: blocks.map((block) => row(block, name, address)),
        none: blocks.length === 0,
        group,
        regions: blocks.some((block) => block.instance && block.instance.label),
        pool_paid: blocks.some((block) => block.pool_sats !== null),
        allocated: blocks.some((block) => block.allocated_sats !== null),
      };
      for (const element of [card, ...also]) bind(element, data, { pool: name });
      filled = true;
    } catch (e) {
      if (!filled) bind(card, { failed: true });
    }
  };
  document.addEventListener("haysher:tip", load);
  load();
}
