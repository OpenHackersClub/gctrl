import { defineConfig } from "vitest/config"

export default defineConfig({
  esbuild: { jsx: "automatic" },
  test: {
    include: ["test/**/*.test.ts", "web/src/**/*.test.ts", "web/src/**/*.test.tsx"],
  },
})
