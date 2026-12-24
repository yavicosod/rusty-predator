# The mailbox for support reports
A small [Cloudflare Worker](https://developers.cloudflare.com/workers/) that takes the reports sent
with **Report a problem** > **Send**. It stores each one for 90 days under a random code. Everything it does is in
[`worker.js`](worker.js).

- **It can't read reports.** The app encrypts them for the developer's public key (a libsodium sealed
  box, [`src/send.rs`](../src/send.rs)). Only the private key opens them, and it is never here.
- **It gives nothing back.** There is no way to read or list reports through it. The developer
  downloads them with their own Cloudflare login.
- **It doesn't record who sent a report.** Request logs are off. Cloudflare itself sees the IP address,
  as with any website, and counts it for a minute to stop floods (about 3 reports a minute per address).
- **It holds no secrets**, and the app holds none either.

Anyone can send it junk, since its address is public. The worst case is that the free plan's 1,000
reports a day are used up; the app then says that the mailbox is full.

## Setting it up (once)
Needs [Node.js](https://nodejs.org) and a free Cloudflare account. In this folder:
1. `npx wrangler login` opens the browser to log in.
2. `npx wrangler deploy` creates the storage and prints the address, such as
   `rusty-predator.<name>.workers.dev`. Put the storage id it prints into `wrangler.toml`.
3. From the main folder, `cargo run --example reports -- keygen <file outside this repository>` makes
   the key pair. **Keep a copy of that file and never publish it.** Without it no report can be opened.
4. Put the address and the public key into `MAILBOX` and `DEVELOPER_KEY` in `src/send.rs`. The
   **Send** button appears once both are set.

## Reading reports
`cargo run --example reports -- fetch <key file> <folder>` downloads the new reports and decrypts them
into the folder. Strangers write them: read them as text, and don't run or follow anything in them.
Delete them there when the problem is solved; the 90 days only cover the mailbox.

## Testing without Cloudflare
`node --test worker.test.mjs` runs the tests. `node worker.test.mjs --serve 8787` runs the mailbox on
this PC and prints what it stores; `cargo run --example reports -- send 127.0.0.1 8787 <key file> <text
file>` sends to it.
