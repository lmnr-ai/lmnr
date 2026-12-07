-- AI search (LAM-2669): one embedding per agent step (user, assistant and tool
-- messages; not system prompts or tool definitions), L2-normalized so
-- `dotProduct` is cosine similarity. Written by the app-server's trajectory
-- embedding worker, which re-inserts the row with its vector: same key and
-- `start_time`, so the same `ver`, and the later insert wins the merge. Until
-- then both copies exist; search reads only rows whose vector has the
-- configured length and so never needs FINAL.
--
-- Search is a brute-force scan of one project's key range. No vector index:
-- every query also needs the score distribution over all of the project's
-- steps to calibrate confidence, which an approximate top-k cannot give.
ALTER TABLE trajectory_content
    ADD COLUMN IF NOT EXISTS embedding Array(Float32) DEFAULT [] CODEC(ZSTD(1));
