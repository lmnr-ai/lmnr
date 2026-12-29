import assert from "node:assert";
import { describe, it } from "node:test";

import { assertNotifyMeAllowed, matchMemberEmails, namedEmailTargets } from "@/lib/actions/alerts/email-targets";

const user = { email: "me@acme.com" };
const key = null;

describe("namedEmailTargets", () => {
  it("subscribes a user by default, as before `emails` existed", () => {
    assert.deepStrictEqual(namedEmailTargets({ caller: user, named: null, notifyMe: undefined }), ["me@acme.com"]);
    assert.deepStrictEqual(namedEmailTargets({ caller: user, named: null, notifyMe: false }), []);
    assert.deepStrictEqual(namedEmailTargets({ caller: { email: null }, named: null, notifyMe: undefined }), []);
  });

  it("takes an explicit list as the whole list", () => {
    assert.deepStrictEqual(namedEmailTargets({ caller: user, named: ["bob@acme.com"], notifyMe: undefined }), [
      "bob@acme.com",
    ]);
    assert.deepStrictEqual(namedEmailTargets({ caller: user, named: [], notifyMe: undefined }), []);
    assert.deepStrictEqual(namedEmailTargets({ caller: user, named: ["me@acme.com"], notifyMe: true }), [
      "me@acme.com",
    ]);
    assert.deepStrictEqual(namedEmailTargets({ caller: user, named: ["bob@acme.com"], notifyMe: true }), [
      "bob@acme.com",
      "me@acme.com",
    ]);
  });

  it("notifies only the members a key names", () => {
    assert.deepStrictEqual(namedEmailTargets({ caller: key, named: null, notifyMe: undefined }), []);
    assert.deepStrictEqual(namedEmailTargets({ caller: key, named: ["bob@acme.com"], notifyMe: null }), [
      "bob@acme.com",
    ]);
  });

  it("rejects notifyMe from a key, whichever value it has", () => {
    for (const notifyMe of [true, false]) {
      assert.throws(() => assertNotifyMeAllowed(key, notifyMe), { status: 400, message: /needs a user token/ });
      assert.throws(() => namedEmailTargets({ caller: key, named: null, notifyMe }), { status: 400 });
    }
    assert.throws(() => namedEmailTargets({ caller: { email: null }, named: null, notifyMe: true }), { status: 400 });
  });
});

describe("matchMemberEmails", () => {
  it("stores the member's own address and reports the rest", () => {
    assert.deepStrictEqual(matchMemberEmails(["Bob@Acme.com ", "bob@acme.com", "eve@x.com"], ["bob@acme.com"]), {
      matched: ["bob@acme.com"],
      unknown: ["eve@x.com"],
    });
  });

  it("prefers an exact match over another member's casing", () => {
    const members = ["Bob@acme.com", "bob@acme.com"];
    assert.deepStrictEqual(matchMemberEmails(["bob@acme.com"], members).matched, ["bob@acme.com"]);
  });
});
