-- How many accepted shares each of a block's hashrates rests on, the find's own share left out: a window read
-- at a find always holds that share, which made a figure read a share high. A figure from fewer than ten shares
-- is not shown. NULL until the find's period is written, and where the rollups hold no work for it.
ALTER TABLE blocks ADD COLUMN hash_rate_shares INTEGER CHECK (hash_rate_shares >= 0);
ALTER TABLE blocks ADD COLUMN pool_hash_rate_shares INTEGER CHECK (pool_hash_rate_shares >= 0);

-- The figures filled before counted the find's own share: each is filled again from the rollups, where they
-- still hold its window.
UPDATE blocks SET hash_rate = NULL, pool_hash_rate = NULL;
