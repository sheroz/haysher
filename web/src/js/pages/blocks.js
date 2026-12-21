// The blocks page, blocks.html: the group's blocks when the pool is in a group, its own otherwise, read again
// when the chain tip moves.

import { attachBlocks } from "../blocks.js";
import "../common.js";

attachBlocks(document.getElementById("blocks"), "/group/blocks?order=found_at", {
  fallback: "/blocks",
  also: [document.getElementById("blocks-intro")],
});
