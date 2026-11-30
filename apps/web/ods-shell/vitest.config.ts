import path from "node:path";
import { defineConfig } from "vitest/config";

const rootNodeModules = path.resolve(__dirname, "../../../node_modules");

export default defineConfig({
  resolve: {
    alias: {
      react: path.join(rootNodeModules, "react"),
      "react-dom": path.join(rootNodeModules, "react-dom"),
    },
    dedupe: ["react", "react-dom"],
  },
  test: {
    exclude: ["e2e/**", "node_modules/**", "dist/**"],
  },
});
