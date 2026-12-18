// Least role that unlocks a control. "admin" also covers owners.
export type RoleLock = "owner" | "admin";

export const ROLE_LOCK_LABEL: Record<RoleLock, string> = {
  owner: "Owners only",
  admin: "Admins only",
};
