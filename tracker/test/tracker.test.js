import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import test from "node:test";

import { buildSuccessBody, MAX_SWARM_PEERS } from "../src/index.js";
import worker, { Swarm } from "../src/worker.js";

test("announces require a Bork user agent", async () => {
  const response = await worker.fetch(new Request("https://tracker.test/announce"), {});

  assert.equal(response.status, 403);
  assert.match(await response.text(), /user agent must start with Bork/);
});

test("announce query processing has a fixed limit", async () => {
  const request = new Request(`https://tracker.test/announce?${"x".repeat(4097)}`, {
    headers: { "User-Agent": "Bork-test" },
  });

  const response = await worker.fetch(request, {});

  assert.match(await response.text(), /announce query is too long/);
});

test("the declared ip overrides the request source address", async () => {
  let forwarded;
  const env = {
    SWARMS: {
      idFromName: (name) => name,
      get: () => ({
        async fetch(request) {
          forwarded = await request.json();
          return new Response("ok");
        },
      }),
    },
  };
  const infoHash = Uint8Array.from({ length: 20 }, (_, index) => index);
  const peerID = Uint8Array.from({ length: 20 }, (_, index) => (240 + index) & 0xff);
  const query = new URLSearchParams({
    port: "6881",
    numwant: "32",
    uploaded: "0",
    downloaded: "0",
    left: "0",
    ip: "10.20.30.40",
  });
  const request = new Request(
    `https://tracker.test/announce?info_hash=${percentEncode(infoHash)}&peer_id=${percentEncode(peerID)}&${query}`,
    {
      headers: { "CF-Connecting-IP": "198.51.100.7", "User-Agent": "Bork-test" },
    },
  );

  const response = await worker.fetch(request, env);

  assert.equal(response.status, 200);
  assert.equal(forwarded.infoHash, "000102030405060708090a0b0c0d0e0f10111213");
  assert.equal(forwarded.peerID, "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff00010203");
  assert.equal(forwarded.address, "0a141e28");
  assert.equal(forwarded.externalIP, "c6336407");
});

test("the compact response includes declared IPv4 and IPv6 peers", async () => {
  const storage = new MemoryStorage();
  const swarm = new Swarm({ storage });
  await announce(swarm, "01".repeat(20), "0a010203", 6881);
  await announce(swarm, "02".repeat(20), "20010db8000000000000000000000001", 7000);

  const response = await announce(swarm, "03".repeat(20), "c0000201", 7001);
  const body = Buffer.from(await response.arrayBuffer());

  assert.equal(body.includes(Uint8Array.of(10, 1, 2, 3, 0x1a, 0xe1)), true);
  assert.equal(
    body.includes(Uint8Array.of(0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0x1b, 0x58)),
    true,
  );
});

test("parallel mappings on one public IP renew and stop independently", async () => {
  const storage = new MemoryStorage();
  const swarm = new Swarm({ storage });
  const owner = "01".repeat(20);
  const observer = "02".repeat(20);
  const ip = "c0000201";
  await Promise.all([6881, 6882].map((port) => announce(swarm, owner, ip, port)));
  const renewal = await announce(swarm, owner, ip, 6881);
  assert.equal(storage.peers.length, 2);
  assert.match(await renewal.text(), /5:peers0:/);

  const first = await announce(swarm, observer, ip, 6883);
  const body = Buffer.from(await first.arrayBuffer());
  assert.ok(body.includes(Buffer.from("c00002011ae1", "hex")));
  assert.ok(body.includes(Buffer.from("c00002011ae2", "hex")));

  await announce(swarm, owner, ip, 6881, true);
  const second = await announce(swarm, observer, ip, 6883);
  const expected = buildSuccessBody(Buffer.from(ip, "hex"), [{ address: ip, port: 6882 }]);
  assert.deepEqual(new Uint8Array(await second.arrayBuffer()), expected);
});

test("numwant limits unique endpoints independently for each announce", async () => {
  const storage = new MemoryStorage();
  const swarm = new Swarm({ storage });
  const owner = "01".repeat(20);
  const ip = "c0000201";
  const candidates = Array.from({ length: 60 }, (_, index) => ({ address: ip, port: 6881 + index }));
  storage.peers = candidates.map((candidate) => ({ ...candidate, peerID: owner, seenAt: Date.now() }));
  storage.peers.unshift({ ...storage.peers[0], peerID: "02".repeat(20) });
  const env = { SWARMS: { idFromName: (name) => name, get: () => swarm } };
  const query = `info_hash=${"a".repeat(20)}&peer_id=${"b".repeat(20)}&port=7000&uploaded=0&downloaded=0&left=0`;
  async function request(numwant, expected) {
    const req = new Request(`https://tracker.test/announce?${query}${numwant}`, {
      headers: { "CF-Connecting-IP": "192.0.2.2", "User-Agent": "Bork-test" },
    });
    const response = await worker.fetch(req, env);
    const body = buildSuccessBody(Uint8Array.of(192, 0, 2, 2), expected);
    assert.deepEqual(new Uint8Array(await response.arrayBuffer()), body);
  }

  await request("&numwant=500", candidates);
  await request("", candidates.slice(0, 50));
  await request("&numwant=-1", candidates.slice(0, 50));
  await request("&numwant=2", candidates.slice(0, 2));
  await request("&numwant=0", []);
});

test("success dictionaries use canonical bencode key order", () => {
  const body = buildSuccessBody(Uint8Array.of(192, 0, 2, 1), []);
  const text = new TextDecoder().decode(body);

  assert.equal(text, "d11:external ip4:\uFFFD\u0000\u0002\u00018:intervali300e5:peers0:6:peers60:e");
});

test("stopped and expired peers release all swarm storage", async () => {
  const storage = new MemoryStorage();
  const swarm = new Swarm({ storage });
  await announce(swarm, "01".repeat(20), "0a010203", 6881);
  await announce(swarm, "02".repeat(20), "0a010204", 6882);

  await announce(swarm, "01".repeat(20), "0a010203", 6881, true);
  assert.equal(storage.peers.length, 1);

  await announce(swarm, "02".repeat(20), "0a010204", 6882, true);
  assert.equal(storage.peers, undefined);
  assert.equal(storage.deleteAllCalls, 1);

  await announce(swarm, "02".repeat(20), "0a010204", 6882);
  storage.peers[0].seenAt = Date.now() - 900_000;
  await swarm.alarm();

  assert.equal(storage.peers, undefined);
  assert.equal(storage.alarmAt, null);
  assert.ok(storage.deleteAllCalls >= 2);
});

test("a swarm has a fixed registration and read limit", async () => {
  const storage = new MemoryStorage();
  const now = Date.now();
  storage.peers = [];
  for (let index = 0; index < MAX_SWARM_PEERS; index += 1) {
    storage.peers.push({
      peerID: index.toString(16).padStart(40, "0"),
      address: "0a010203",
      port: 6881 + index,
      seenAt: now,
    });
  }

  const expected = buildSuccessBody(Uint8Array.of(10, 1, 2, 4), storage.peers);
  const reply = await announce(new Swarm({ storage }), "ff".repeat(20), "0a010204", 6882, false, MAX_SWARM_PEERS);
  assert.deepEqual(new Uint8Array(await reply.arrayBuffer()), expected);

  assert.equal(storage.peers.length, MAX_SWARM_PEERS);
  assert.equal(storage.peers.some((peer) => peer.peerID === "0".repeat(40)), false);
  assert.equal(storage.peers.some((peer) => peer.peerID === "ff".repeat(20) && peer.address === "0a010204"), true);
  assert.equal(storage.getCalls, 1);
});

async function announce(swarm, peerID, address, port, stopped = false, numWant = 32) {
  return swarm.fetch(
    new Request("https://swarm/announce", {
      method: "POST",
      body: JSON.stringify({
        peerID,
        address,
        externalIP: address,
        port,
        numWant,
        stopped,
      }),
    }),
  );
}

function percentEncode(value) {
  return Array.from(value, (byte) => `%${byte.toString(16).padStart(2, "0")}`).join("");
}

class MemoryStorage {
  constructor() {
    this.kv = this;
    this.peers = undefined;
    this.alarmAt = null;
    this.deleteAllCalls = 0;
    this.getCalls = 0;
  }

  get() {
    this.getCalls += 1;
    return this.peers;
  }

  put(key, value) {
    assert.equal(key, "peers");
    this.peers = value;
  }

  async deleteAll() {
    this.deleteAllCalls += 1;
    this.peers = undefined;
    this.alarmAt = null;
  }

  async setAlarm(time) {
    this.alarmAt = time;
  }
}
