// `node --test mailbox/worker.test.mjs`. With `--serve PORT` it runs the mailbox on this PC instead
// and prints every stored report, for the end-to-end test (see README.md).
import assert from "node:assert/strict";
import http from "node:http";
import test from "node:test";
import worker, { MAX_BYTES } from "./worker.js";

function mailbox({ allowed = true, full = false } = {}) {
  const stored = new Map();
  return {
    stored,
    LIMIT: { limit: async () => ({ success: allowed }) },
    REPORTS: {
      put: async (key, value, options) => {
        if (full) throw new Error("limit");
        stored.set(key, { value, options });
      },
    },
  };
}

const good = "RPR1 " + "ab".repeat(100);
const post = (body, env, headers = {}) =>
  worker.fetch(
    new Request("https://mailbox.test/report", {
      method: "POST",
      body,
      headers: { "content-length": String(body.length), "cf-connecting-ip": "203.0.113.7", ...headers },
    }),
    env,
  );

if (process.argv[2] === "--serve") {
  const env = mailbox();
  http
    .createServer(async (req, res) => {
      const chunks = [];
      for await (const c of req) chunks.push(c);
      const body = req.method === "POST" ? Buffer.concat(chunks) : undefined;
      const r = await worker.fetch(
        new Request(`http://127.0.0.1${req.url}`, { method: req.method, headers: req.headers, body }),
        env,
      );
      const text = await r.text();
      if (r.status === 201) console.log(text, env.stored.get(text).value);
      res.writeHead(r.status).end(text);
    })
    .listen(Number(process.argv[3]), "127.0.0.1", () => console.log("ready"));
} else {
  test("stores a report for 90 days and answers with its code", async () => {
    const env = mailbox();
    const r = await post(good, env);
    const code = await r.text();
    assert.equal(r.status, 201);
    assert.match(code, /^[A-HJ-NP-Z2-9]{4}-[A-HJ-NP-Z2-9]{4}$/);
    assert.deepEqual([...env.stored], [[code, { value: good, options: { expirationTtl: 7776000 } }]]);
  });

  test("stores nothing about the sender", async () => {
    const env = mailbox();
    await post(good, env, { "user-agent": "secret-agent" });
    const all = JSON.stringify([...env.stored]);
    assert.ok(!all.includes("203.0.113.7") && !all.includes("secret-agent"));
  });

  test("refuses everything else", async () => {
    const env = mailbox();
    const status = async (r) => (await r).status;
    assert.equal(await status(post("hello", env)), 400);
    assert.equal(await status(post("RPR1 " + "ab".repeat(48), env)), 400, "an empty text");
    assert.equal(await status(post(good + "x", env)), 400);
    assert.equal(await status(post("RPR1 " + "a".repeat(MAX_BYTES), env)), 413);
    assert.equal(await status(post(good, env, { "content-length": "x" })), 411);
    assert.equal(await status(post("RPR1 " + "ab".repeat(MAX_BYTES), env, { "content-length": "9" })), 400);
    assert.equal(await status(post(good, mailbox({ allowed: false }))), 429);
    assert.equal(await status(post(good, mailbox({ full: true }))), 503);
    assert.equal(await status(worker.fetch(new Request("https://mailbox.test/report"), env)), 405, "no reading");
    assert.equal(await status(worker.fetch(new Request("https://mailbox.test/"), env)), 404);
    assert.equal(env.stored.size, 0);
  });
}
