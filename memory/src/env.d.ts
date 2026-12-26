// Secrets, set with `wrangler secret put`, or in `.dev.vars` for `wrangler dev`.
interface Secrets {
  /** Opens every method of every tenant over HTTP. */
  ADMIN_TOKEN?: string;
  /** Signs the tokens of the tenants, 32 characters or more. Changed, it ends them all. */
  TOKEN_SECRET?: string;
  /** Workers AI, for embeddings. */
  AI?: Ai;
  /** The Vectorize index. Its dimensions must be those of the embedding model. */
  VECTORIZE?: Vectorize;
  /** Without Workers AI: a server that speaks the embeddings API of OpenAI. */
  EMBED_URL?: string;
  /** The embedding model. Default: @cf/baai/bge-base-en-v1.5. */
  EMBED_MODEL?: string;
  /** For the model that reads events out of messages. Without it nothing is extracted. */
  ANTHROPIC_API_KEY?: string;
  /** The model that reads. Default: claude-haiku-5-5. */
  EXTRACT_MODEL?: string;
}

interface Env extends Secrets {}

declare namespace Cloudflare {
  interface Env extends Secrets {}
}
