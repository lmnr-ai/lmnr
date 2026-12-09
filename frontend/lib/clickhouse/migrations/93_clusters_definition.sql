-- A defined cluster's one-sentence membership check (LAM-2609). The LLM
-- clusterer writes it once, when an undefined L0 cluster reaches critical mass
-- and becomes a visible L1, and shows it to every later join call; it is never
-- rewritten. Empty for L0s, L2 parents, and clusters from the organic
-- clusterer. Appended last: the app-server's `CHCluster` row maps columns by
-- position, and ADD COLUMN appends.
ALTER TABLE signal_event_clusters ADD COLUMN IF NOT EXISTS definition String DEFAULT '';
