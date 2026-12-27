// Set with `wrangler secret put`, or in `.dev.vars` for `wrangler dev`.
interface Secrets {
  /** Registers and revokes devices. Without it no one can. */
  TOKEN?: string;
  /** The seed of the server's Ed25519 key (contract C5 §3.1), in hex. */
  SERVER_KEY?: string;
}

interface Env extends Secrets {}

declare namespace Cloudflare {
  interface Env extends Secrets {}
}
