import { lookup as dnsLookup, type LookupAddress } from "node:dns";
import { request as httpsRequest } from "node:https";
import { BlockList, isIP, type LookupFunction } from "node:net";

import { ApiError } from "@/lib/api/errors";

// Requests to a user-supplied host (the hybrid data plane) run on our servers, so they must
// never reach loopback, the VPC, or the cloud metadata endpoint. Every hop is checked: IP
// literals here, hostnames in `publicOnlyLookup` at connect time, so the socket only ever
// opens to an address that passed the check (no DNS-rebinding window). The app-server twin
// is `app-server/src/data_plane/egress.rs`; keep the ranges in sync.

const MAX_REDIRECTS = 5;
const REQUEST_TIMEOUT_MS = 15_000;

// `BlockList` matches an IPv4 address against IPv6 rules through its `::ffff:` mapping (and the
// reverse), so the two families live in separate lists and each address is checked against one.
const nonPublicIpv4 = (() => {
  const list = new BlockList();
  list.addSubnet("0.0.0.0", 8, "ipv4"); // "this network"
  list.addSubnet("10.0.0.0", 8, "ipv4"); // private
  list.addSubnet("100.64.0.0", 10, "ipv4"); // carrier-grade NAT
  list.addSubnet("127.0.0.0", 8, "ipv4"); // loopback
  list.addSubnet("169.254.0.0", 16, "ipv4"); // link-local, cloud metadata
  list.addSubnet("172.16.0.0", 12, "ipv4"); // private
  list.addSubnet("192.0.0.0", 24, "ipv4"); // IETF protocol assignments
  list.addSubnet("192.0.2.0", 24, "ipv4"); // documentation
  list.addSubnet("192.168.0.0", 16, "ipv4"); // private
  list.addSubnet("198.18.0.0", 15, "ipv4"); // benchmarking
  list.addSubnet("198.51.100.0", 24, "ipv4"); // documentation
  list.addSubnet("203.0.113.0", 24, "ipv4"); // documentation
  list.addSubnet("224.0.0.0", 3, "ipv4"); // multicast, reserved, broadcast
  return list;
})();

// Only global unicast (2000::/3) is public. Blocking everything outside it covers `::`, `::1`,
// NAT64 `64:ff9b::/96`, ULA `fc00::/7` (incl. AWS metadata `fd00:ec2::254`), link-local and multicast.
const nonPublicIpv6 = (() => {
  const list = new BlockList();
  list.addSubnet("::", 3, "ipv6");
  list.addSubnet("4000::", 2, "ipv6");
  list.addSubnet("8000::", 1, "ipv6");
  list.addSubnet("2001::", 23, "ipv6"); // IETF protocol assignments (Teredo, benchmarking, …)
  list.addSubnet("2001:db8::", 32, "ipv6"); // documentation
  list.addSubnet("2002::", 16, "ipv6"); // 6to4, embeds an arbitrary IPv4
  list.addSubnet("3fff::", 20, "ipv6"); // documentation
  return list;
})();

const ipv4Mapped = (() => {
  const list = new BlockList();
  list.addSubnet("::ffff:0:0", 96, "ipv6");
  return list;
})();

export const isPublicIp = (address: string): boolean => {
  switch (isIP(address)) {
    case 4:
      return !nonPublicIpv4.check(address, "ipv4");
    case 6:
      return ipv4Mapped.check(address, "ipv6")
        ? !nonPublicIpv4.check(address, "ipv6")
        : !nonPublicIpv6.check(address, "ipv6");
    default:
      return false;
  }
};

const urlHost = (url: URL): string => url.hostname.replace(/^\[(.*)\]$/, "$1");

/**
 * Parses a user-supplied URL and rejects anything that is not HTTPS to a hostname or a public IP.
 * Hostnames are checked again when resolved, on every request.
 */
export const parsePublicHttpsUrl = (raw: string): URL => {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new ApiError("URL is not valid.", 400);
  }
  if (url.protocol !== "https:") {
    throw new ApiError("URL must use HTTPS.", 400);
  }
  const host = urlHost(url);
  if (isIP(host) !== 0 && !isPublicIp(host)) {
    throw new ApiError("URL must point to a public address.", 400);
  }
  return url;
};

class NonPublicAddressError extends ApiError {
  constructor(hostname: string) {
    super(`${hostname} does not resolve to a public address.`, 400);
    this.name = "NonPublicAddressError";
  }
}

const publicOnlyLookup: LookupFunction = (hostname, options, callback) => {
  dnsLookup(hostname, { ...options, all: true }, (error, addresses: LookupAddress[]) => {
    if (error) {
      callback(error, "", 0);
      return;
    }
    const allowed = addresses.filter(({ address }) => isPublicIp(address));
    if (allowed.length === 0) {
      callback(new NonPublicAddressError(hostname), "", 0);
      return;
    }
    if (options.all) {
      callback(null, allowed);
    } else {
      callback(null, allowed[0].address, allowed[0].family);
    }
  });
};

type HopRequest = {
  method: string;
  headers: Record<string, string>;
  body?: string;
};

type HopResponse = {
  status: number;
  location?: string;
};

// Sends one request without following redirects. The body is discarded: what a user-supplied
// host answers is never relayed to the caller, only its status.
const sendHop = (url: URL, { method, headers, body }: HopRequest): Promise<HopResponse> =>
  new Promise((resolve, reject) => {
    const req = httpsRequest(url, { method, headers, lookup: publicOnlyLookup }, (res) => {
      res.resume();
      res.on("end", () => resolve({ status: res.statusCode ?? 0, location: res.headers.location }));
      res.on("error", reject);
    });
    req.setTimeout(REQUEST_TIMEOUT_MS, () => req.destroy(new Error("Request timed out")));
    req.on("error", reject);
    req.end(body);
  });

/**
 * POSTs JSON to a user-supplied HTTPS URL and returns the final status. Redirects are followed
 * like `fetch` does (301/302/303 become a bodiless GET, the `Authorization` header is dropped
 * when the origin changes), but each hop must pass `parsePublicHttpsUrl` and `publicOnlyLookup`.
 * Throws `ApiError` (400) when a hop is not public, plain `Error` on network failure.
 */
export const postJsonToPublicHttps = async (
  rawUrl: string,
  headers: Record<string, string>,
  body: unknown
): Promise<number> => {
  let url = parsePublicHttpsUrl(rawUrl);
  let request: HopRequest = {
    method: "POST",
    headers: { ...headers, "Content-Type": "application/json" },
    body: JSON.stringify(body),
  };

  for (let hop = 0; ; hop++) {
    const { status, location } = await sendHop(url, request);
    if (status < 300 || status >= 400 || !location) {
      return status;
    }
    if (hop >= MAX_REDIRECTS) {
      throw new ApiError("Too many redirects.", 400);
    }

    const next = parsePublicHttpsUrl(new URL(location, url).toString());
    const nextHeaders = { ...request.headers };
    if (next.origin !== url.origin) {
      delete nextHeaders.Authorization;
    }
    if (status === 307 || status === 308) {
      request = { ...request, headers: nextHeaders };
    } else {
      delete nextHeaders["Content-Type"];
      request = { method: "GET", headers: nextHeaders };
    }
    url = next;
  }
};

/** Resolves the URL's host and rejects it unless it has a public address, for save-time checks. */
export const assertPublicHttpsUrl = async (rawUrl: string): Promise<void> => {
  const url = parsePublicHttpsUrl(rawUrl);
  const host = urlHost(url);
  if (isIP(host) !== 0) {
    return;
  }
  await new Promise<void>((resolve, reject) => {
    publicOnlyLookup(host, { all: true }, (error) => {
      if (!error) {
        resolve();
      } else if (error instanceof ApiError) {
        reject(error);
      } else {
        reject(new ApiError(`${host} could not be resolved.`, 400));
      }
    });
  });
};
