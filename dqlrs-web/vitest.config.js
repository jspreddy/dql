// Unit tests for the modules in static/. They run in Node; the modules they test don't touch
// the DOM. Browser behavior is covered by the Playwright suite in playwright/.
import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["tests/**/*.test.mjs"],
    environment: "node",
  },
});
