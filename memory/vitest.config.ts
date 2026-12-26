import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

export default defineConfig({
  // The machines of the CI are half as fast as one at home, and some tests go through many histories.
  test: { testTimeout: 30_000 },
  plugins: [
    cloudflareTest({
      wrangler: { configPath: "./wrangler.jsonc" },
      // No key, whatever .dev.vars holds: a test must not call a paid model, nor a server.
      miniflare: { bindings: { ADMIN_TOKEN: "test-admin", TOKEN_SECRET: "test-secret-of-32-characters-or-more", ANTHROPIC_API_KEY: "", EMBED_URL: "" } },
    }),
  ],
});
