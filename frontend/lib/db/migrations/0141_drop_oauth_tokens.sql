-- Sign-in no longer stores IdP tokens (lib/auth.ts account hooks); drop the ones already saved.
UPDATE accounts SET access_token = NULL, refresh_token = NULL, id_token = NULL;
