import { defineConfig, type UserConfig } from "tsdown";

const config: UserConfig = defineConfig({
  entry: ["src/index.ts"],
  format: ["esm"],
  platform: "browser",
  target: "es2022",
  dts: true,
  outExtensions: () => ({ js: ".mjs", dts: ".d.mts" }),
});

export default config;
