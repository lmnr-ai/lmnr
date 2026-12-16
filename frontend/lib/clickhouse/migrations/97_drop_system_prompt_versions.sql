-- Drop the system-prompt versioning tables (migration 56). Signals stopped
-- reading system-prompt versions and input extraction keys on user-template
-- versions (migration 67), so nothing reads them and the pipeline that wrote
-- them is gone.
DROP TABLE IF EXISTS system_prompt_versions;
DROP TABLE IF EXISTS system_prompt_version_defs;
