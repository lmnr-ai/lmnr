import { ApiError } from "@/lib/api/errors";

// Which emails an alert write targets. Kept free of the database so it can be tested on its own.

/** A signed-in user, or null for a project API key: a key has no user, and never stands in for its creator. */
export type AlertCaller = { email: string | null } | null;

/** The caller's own email for `notifyMe`, which only a user with an email can set. */
export function ownEmail(caller: AlertCaller): string {
  if (!caller?.email) throw new ApiError("Your account has no email, so notifyMe can't be set", 400);
  return caller.email;
}

export function assertNotifyMeAllowed(caller: AlertCaller, notifyMe: boolean | null | undefined) {
  if (caller === null && notifyMe != null) {
    throw new ApiError(
      "notifyMe needs a user token: a project API key has no user to notify. Name workspace members in emails instead.",
      400
    );
  }
}

/**
 * The email targets of a new alert: the members the request names, plus the caller. The caller is
 * on by default only when the request names no `emails`; an explicit list is the whole list.
 */
export function namedEmailTargets(input: {
  caller: AlertCaller;
  /** Resolved member emails, or null when the request has no `emails`. */
  named: string[] | null;
  notifyMe: boolean | null | undefined;
}): string[] {
  const { caller, named, notifyMe } = input;
  assertNotifyMeAllowed(caller, notifyMe);
  if (notifyMe) return [...new Set([...(named ?? []), ownEmail(caller)])];
  // An account without an email simply gets no email target by default.
  if (named === null && notifyMe == null && caller?.email) return [caller.email];
  return named ?? [];
}

/**
 * Matches the requested emails to members' stored addresses, ignoring case. `users.email` is unique
 * only case-sensitively, so an exact match wins over another member's differently cased address.
 */
export function matchMemberEmails(requested: string[], members: string[]): { matched: string[]; unknown: string[] } {
  const matched = new Set<string>();
  const unknown: string[] = [];
  for (const raw of requested) {
    const email = raw.trim();
    const member = members.find((m) => m === email) ?? members.find((m) => m.toLowerCase() === email.toLowerCase());
    if (member) matched.add(member);
    else unknown.push(raw);
  }
  return { matched: [...matched], unknown };
}
