// SPDX-License-Identifier: AGPL-3.0-only
import { defineConfig } from "vite";
import tailwind from "@tailwindcss/vite";
export default defineConfig({
  plugins: [tailwind()],
  build: { chunkSizeWarningLimit: 1100 },
});
