// What `wrangler types` cannot know: the secret, set with
// `wrangler secret put RUNTIME_TOKEN` and never written down here.
interface Env {
  RUNTIME_TOKEN?: string;
}
