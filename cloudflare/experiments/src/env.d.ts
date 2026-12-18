// What `wrangler types` cannot know: the secret, set with
// `wrangler secret put LAB_TOKEN` and never written down here.
interface Env {
  LAB_TOKEN?: string;
}
