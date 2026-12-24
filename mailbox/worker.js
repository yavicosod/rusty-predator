// The mailbox for support reports: a Cloudflare Worker that takes an encrypted report, stores it for
// 90 days and answers with a random code. It can't read reports (only the developer's private key
// opens them), gives none back, and neither stores nor logs who sent one.

export const MAX_BYTES = 512 * 1024;
const KEEP_SECONDS = 90 * 24 * 60 * 60;
// 32 characters that can't be mistaken for each other (no I, O, 0, 1).
const ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
// What `src/send.rs` makes: a sealed box (48 bytes more than the text) in hex.
const REPORT = /^RPR1 (?:[0-9a-f]{2}){49,}$/;

function newCode() {
  const c = [...crypto.getRandomValues(new Uint8Array(8))].map((b) => ALPHABET[b % 32]).join("");
  return `${c.slice(0, 4)}-${c.slice(4)}`;
}

const answer = (status, text) =>
  new Response(text, { status, headers: { "content-type": "text/plain", "cache-control": "no-store" } });

export default {
  async fetch(request, env) {
    if (new URL(request.url).pathname !== "/report") return answer(404, "not found");
    if (request.method !== "POST") return answer(405, "only POST");

    // Counted in memory by Cloudflare for a minute, never stored by this Worker.
    const sender = request.headers.get("cf-connecting-ip") ?? "";
    if (!(await env.LIMIT.limit({ key: sender })).success) return answer(429, "too many reports");

    // The length is checked before the body is read.
    const length = Number(request.headers.get("content-length") ?? NaN);
    if (!Number.isInteger(length)) return answer(411, "length required");
    if (length > MAX_BYTES) return answer(413, "too large");
    const report = await request.text();
    if (report.length > MAX_BYTES || !REPORT.test(report)) return answer(400, "not a report");

    const code = newCode();
    try {
      await env.REPORTS.put(code, report, { expirationTtl: KEEP_SECONDS });
    } catch {
      // The daily limit of the free plan, or an outage.
      return answer(503, "mailbox full");
    }
    return answer(201, code);
  },
};
