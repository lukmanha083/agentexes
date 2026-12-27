import { mergeConfig } from "vitest/config";
import base from "../vitest.config.ts";

export default mergeConfig(base, { test: { include: ["eval/common-load.ts"], testTimeout: 900_000, disableConsoleIntercept: true } });
