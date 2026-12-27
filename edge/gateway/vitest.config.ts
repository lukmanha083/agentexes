import { cloudflareTest, readD1Migrations } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

export default defineConfig(async () => ({
  test: { testTimeout: 30_000 },
  plugins: [
    cloudflareTest({
      wrangler: { configPath: "./test/wrangler.jsonc" },
      miniflare: {
        bindings: {
          TOKEN: "a-token-of-the-tests-32-characters",
          // Test 2 of RFC 8032 §7.1, as in the example of contract C6 §2.4.
          SERVER_KEY: "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
          MIGRATIONS: await readD1Migrations("./migrations"),
        },
      },
    }),
  ],
}));
