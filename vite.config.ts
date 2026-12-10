import { configDefaults, defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  resolve: {
    conditions: ["browser"]
  },
  server: {
    port: 5173,
    strictPort: true
  },
  test: {
    globals: true,
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    exclude: [...configDefaults.exclude, ".superpowers/**"],
    server: {
      deps: {
        inline: ["@testing-library/svelte", "@testing-library/svelte-core"]
      }
    }
  }
});
