// Set with `wrangler secret put`, or in `.dev.vars` for `wrangler dev`.
interface Secrets {
  /** Opens every site, over HTTP. Without it the door is shut. */
  TOKEN?: string;
}

interface Env extends Secrets {}

declare namespace Cloudflare {
  interface Env extends Secrets {}
}
