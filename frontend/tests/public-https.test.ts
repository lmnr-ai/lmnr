import assert from "node:assert/strict";
import { test } from "node:test";

import { assertPublicHttpsUrl, isPublicIp, parsePublicHttpsUrl } from "@/lib/net/public-https";

test("isPublicIp rejects loopback, private, link-local and metadata ranges", () => {
  for (const ip of [
    "0.0.0.0",
    "10.1.2.3",
    "100.64.0.1",
    "127.0.0.1",
    "169.254.169.254",
    "172.16.0.1",
    "192.0.0.192",
    "192.168.1.1",
    "198.18.0.1",
    "224.0.0.1",
    "255.255.255.255",
    "::",
    "::1",
    "::ffff:127.0.0.1",
    "::ffff:7f00:1",
    "::ffff:10.0.0.1",
    "64:ff9b::7f00:1",
    "fd00:ec2::254",
    "fe80::1",
    "ff02::1",
    "2001::1",
    "2001:db8::1",
    "2002:7f00:1::1",
    "localhost",
  ]) {
    assert.equal(isPublicIp(ip), false, ip);
  }
});

test("isPublicIp allows public IPv4 and global unicast IPv6", () => {
  for (const ip of ["1.1.1.1", "8.8.8.8", "52.94.236.248", "::ffff:8.8.8.8", "2606:4700:4700::1111"]) {
    assert.equal(isPublicIp(ip), true, ip);
  }
});

test("parsePublicHttpsUrl requires HTTPS and a public IP literal", () => {
  assert.equal(parsePublicHttpsUrl("https://dp.example.com/base").hostname, "dp.example.com");
  assert.equal(parsePublicHttpsUrl("https://8.8.8.8/v1").hostname, "8.8.8.8");
  for (const url of [
    "not a url",
    "http://dp.example.com",
    "https://127.0.0.1:3000/api/workspaces",
    // WHATWG parsing normalizes alternate IPv4 spellings to dotted form.
    "https://2130706433/",
    "https://0x7f.1/",
    "https://[::ffff:169.254.169.254]/",
    "https://[::1]:8000/",
  ]) {
    assert.throws(() => parsePublicHttpsUrl(url), url);
  }
});

test("assertPublicHttpsUrl rejects hostnames that resolve to loopback", async () => {
  await assert.rejects(assertPublicHttpsUrl("https://localhost:8000/"), /public address/);
});
