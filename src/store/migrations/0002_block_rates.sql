-- What a block's tables give at its find: the network difficulty, from the header's bits, and the finder's
-- and its pool's hashrate.

-- The compact target the block was mined against, from its header. NULL where no copy of the block could be
-- read.
ALTER TABLE blocks ADD COLUMN bits INTEGER CHECK (bits BETWEEN 0 AND 4294967295);
-- The finder's and its pool's hashrate over the 10 minutes up to the find, in hashes a second, from the
-- rollups. NULL until the find's period is written, and where the rollups hold no work for it.
ALTER TABLE blocks ADD COLUMN hash_rate REAL CHECK (hash_rate >= 0);
ALTER TABLE blocks ADD COLUMN pool_hash_rate REAL CHECK (pool_hash_rate >= 0);

-- A pool's work over a span, as a block's pool hashrate reads it.
CREATE INDEX rollups_by_pool ON rollups (pool, start);
