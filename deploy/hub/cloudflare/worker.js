import { DurableObject } from "cloudflare:workers";
import { Buffer } from "node:buffer";
import { createHash, randomBytes, timingSafeEqual, verify, X509Certificate } from "node:crypto";

const MAX_SOCKETS = 64;
const MAX_LISTENERS = 32;
const MAX_NODES = 1000;
const STALE_MS = 90 * 24 * 60 * 60 * 1000;
const CLAIM_MS = 10_000;
const MAX_REQUEST = 16 * 1024;
const MAX_FRAME = 32 * 1024;

const paths = new Map([
  ["/v1/hub/lookup", false],
  ["/v1/hub/report", true],
  ["/v1/hub/listen", true],
  ["/v1/hub/dial", false],
  ["/v1/hub/accept", true],
]);

function nonce() {
  return randomBytes(16).toString("hex");
}

function accessAllowed(key, header) {
  if (typeof key !== "string" || key.length < 16 || !header?.startsWith("Bearer ")) return false;
  const supplied = Buffer.from(header.slice(7));
  const expected = Buffer.from(key);
  return supplied.length === expected.length && timingSafeEqual(supplied, expected);
}

function ownerOf(request, state) {
  const { certificate, proof } = request;
  if (typeof certificate !== "string" || !/^(?:[0-9a-f]{2}){1,2048}$/.test(certificate)
      || typeof proof !== "string" || !/^[0-9a-f]{128}$/.test(proof)) return null;
  try {
    const der = Buffer.from(certificate, "hex");
    const cert = new X509Certificate(der);
    // Hash the parsed certificate, so trailing bytes cannot create an alternate identity.
    if (!der.equals(cert.raw)) return null;
    const signed = Buffer.from(`agent-cli-x hub websocket v1\n${state.path}\n${state.challenge}`);
    const valid = verify("sha256", signed, {
      key: cert.publicKey.export({ format: "pem", type: "spki" }),
      dsaEncoding: "ieee-p1363",
    }, Buffer.from(proof, "hex"));
    return valid ? `sha256:${createHash("sha256").update(cert.raw).digest("hex")}` : null;
  } catch {
    return null;
  }
}

function success(ws, body, close = true) {
  ws.send(JSON.stringify({ body }));
  if (close) ws.close(1000);
}

function fail(ws, status, code, message) {
  ws.send(JSON.stringify({ status, error: { code, message } }));
  ws.close(1000);
}

function validAddress(address) {
  if (typeof address !== "string" || !/^[!-~]{1,255}$/.test(address)) return false;
  const match = /^.+:([0-9]{1,5})$/.exec(address);
  return match !== null && Number(match[1]) > 0 && Number(match[1]) <= 65535;
}

function preferSource(addrs, source) {
  if (!source || !/^(?:\d{1,3}\.){3}\d{1,3}$/.test(source) || source.startsWith("127.")) return;
  const index = addrs.findIndex((a) => a.slice(0, a.lastIndexOf(":")) === source);
  if (index >= 0) {
    addrs.unshift(addrs.splice(index, 1)[0]);
  } else {
    addrs.push(source + addrs[0].slice(addrs[0].lastIndexOf(":")));
  }
}

export default {
  fetch(request, env) {
    return env.HUB.getByName("hub").fetch(request);
  },
};

export class Hub extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec(`CREATE TABLE IF NOT EXISTS nodes (
      fingerprint TEXT PRIMARY KEY,
      name TEXT NOT NULL,
      addrs TEXT NOT NULL,
      seen INTEGER NOT NULL
    )`);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  sockets() {
    return this.ctx.getWebSockets().filter((ws) => ws.readyState === WebSocket.OPEN);
  }

  listener(fingerprint) {
    return this.sockets().find((ws) => {
      const state = ws.deserializeAttachment();
      return state.phase === "listener" && state.owner === fingerprint;
    });
  }

  socket(id) {
    return this.ctx.getWebSockets(id).find((ws) => ws.readyState === WebSocket.OPEN);
  }

  fetch(request) {
    const path = new URL(request.url).pathname;
    if (request.method === "GET" && path === "/") {
      return Response.json({ service: "agent-cli-x Hub", transport: "websocket" });
    }
    if (request.method !== "GET" || !paths.has(path)) {
      return new Response("Not found", { status: 404 });
    }
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("WebSocket required", { status: 426 });
    }
    if (!accessAllowed(this.env.HUB_JOIN_KEY, request.headers.get("Authorization"))) {
      return new Response("Wrong Hub join key", { status: 401 });
    }
    const now = Date.now();
    const sockets = this.sockets();
    let active = 0;
    for (const ws of sockets) {
      const state = ws.deserializeAttachment();
      if (state.deadline && state.deadline <= now) ws.close(1008, "Hub handshake expired");
      else active += 1;
    }
    if (active >= MAX_SOCKETS) return new Response("Hub is busy", { status: 503 });

    const [client, server] = Object.values(new WebSocketPair());
    const id = nonce();
    const challenge = paths.get(path) ? nonce() : null;
    this.ctx.acceptWebSocket(server, [id]);
    server.serializeAttachment({
      id, path, challenge, phase: "request", deadline: now + CLAIM_MS,
      source: request.headers.get("CF-Connecting-IP"),
    });
    if (challenge) server.send(challenge);
    return new Response(null, { status: 101, webSocket: client });
  }

  report(ws, owner, { name, addrs }, source) {
    if (!Array.isArray(addrs) || addrs.length < 1 || addrs.length > 8 || !addrs.every(validAddress)) {
      return fail(ws, 400, "bad_request", "addrs must be 1-8 host:port entries");
    }
    preferSource(addrs, source);
    const now = Date.now();
    const known = this.sql.exec("SELECT 1 FROM nodes WHERE fingerprint = ?", owner).toArray().length > 0;
    if (!known) {
      const count = () => this.sql.exec("SELECT COUNT(*) AS total FROM nodes").one().total;
      if (count() >= MAX_NODES) {
        this.sql.exec("DELETE FROM nodes WHERE seen <= ?", now - STALE_MS);
        if (count() >= MAX_NODES) return fail(ws, 503, "busy", "Hub is full");
      }
    }
    const clean = typeof name === "string" ? [...name.replace(/\p{Cc}/gu, "")].slice(0, 64).join("") : "";
    this.sql.exec(`INSERT INTO nodes (fingerprint, name, addrs, seen) VALUES (?, ?, ?, ?)
      ON CONFLICT(fingerprint) DO UPDATE SET name = excluded.name, addrs = excluded.addrs, seen = excluded.seen`,
    owner, clean, JSON.stringify(addrs), now);
    success(ws, { ok: true });
  }

  lookup(ws, fingerprint) {
    const record = this.sql.exec("SELECT addrs, seen FROM nodes WHERE fingerprint = ?", fingerprint).toArray()[0];
    const relay_online = Boolean(this.listener(fingerprint));
    success(ws, record ? {
      found: true, relay_online, addrs: JSON.parse(record.addrs),
      seen_secs: Math.max(0, Math.floor((Date.now() - record.seen) / 1000)),
    } : { found: false, relay_online });
  }

  listen(ws, id, owner) {
    const old = this.listener(owner);
    if (old) {
      old.close(1000, "Relay listener replaced");
    } else if (this.sockets().filter((s) => s.deserializeAttachment().phase === "listener").length >= MAX_LISTENERS) {
      return fail(ws, 503, "busy", "Hub relay listener limit reached");
    }
    ws.serializeAttachment({ id, phase: "listener", owner });
    success(ws, {}, false);
  }

  dial(ws, id, owner) {
    const listener = this.listener(owner);
    if (!listener) {
      return fail(ws, 502, "connect", "peer relay offline; check agent-cli-x hub status on the peer");
    }
    ws.serializeAttachment({ id, phase: "waiting", owner, deadline: Date.now() + CLAIM_MS });
    listener.send(id);
  }

  accept(ws, id, owner, ticket) {
    const caller = typeof ticket === "string" && /^[0-9a-f]{32}$/.test(ticket) ? this.socket(ticket) : null;
    const state = caller?.deserializeAttachment();
    if (state?.phase !== "waiting" || state.owner !== owner || state.deadline <= Date.now()) {
      return fail(ws, 403, "policy_denied", "invalid or expired relay ticket");
    }
    ws.serializeAttachment({ id, phase: "relay", peer: ticket });
    caller.serializeAttachment({ id: ticket, phase: "relay", peer: id });
    success(ws, {}, false);
    success(caller, {}, false);
  }

  webSocketMessage(ws, message) {
    const state = ws.deserializeAttachment();
    try {
      if (state.phase === "relay") {
        const peer = this.socket(state.peer);
        if (!peer) return ws.close(1000, "Relay peer closed");
        if ((message instanceof ArrayBuffer && message.byteLength <= MAX_FRAME)
            || message === "fin") return peer.send(message);
        this.closeRelay(ws, 1008, "Invalid relay frame");
        return;
      }
      if (state.phase !== "request" || state.deadline <= Date.now()
          || typeof message !== "string" || message.length > MAX_REQUEST) {
        return ws.close(1008, "Invalid Hub message");
      }
      let request;
      try {
        request = JSON.parse(message);
      } catch {
        return fail(ws, 400, "bad_request", "invalid Hub JSON");
      }
      const body = request?.body;
      if (body === null || typeof body !== "object" || Array.isArray(body)) {
        return fail(ws, 400, "bad_request", "invalid Hub request body");
      }
      const owner = state.challenge ? ownerOf(request, state) : null;
      if (state.challenge && !owner) {
        return fail(ws, 403, "policy_denied", "valid machine certificate proof required");
      }
      const fingerprint = typeof body.fingerprint === "string" && /^sha256:[0-9a-f]{64}$/i.test(body.fingerprint)
        ? body.fingerprint.toLowerCase() : "";
      switch (state.path) {
        case "/v1/hub/lookup": return this.lookup(ws, fingerprint);
        case "/v1/hub/report": return this.report(ws, owner, body, state.source);
        case "/v1/hub/listen": return this.listen(ws, state.id, owner);
        case "/v1/hub/dial": return this.dial(ws, state.id, fingerprint);
        case "/v1/hub/accept": return this.accept(ws, state.id, owner, body.ticket);
      }
    } catch {
      this.closeRelay(ws, 1011, "Hub request failed");
    }
  }

  closeRelay(ws, code, reason) {
    const state = ws.deserializeAttachment();
    if (state?.phase === "relay") this.socket(state.peer)?.close(code, reason);
    if (ws.readyState === WebSocket.OPEN) ws.close(code, reason);
  }

  webSocketClose(ws) {
    this.closeRelay(ws, 1000, "Relay peer closed");
  }

  webSocketError(ws) {
    this.closeRelay(ws, 1011, "Relay connection failed");
  }
}
