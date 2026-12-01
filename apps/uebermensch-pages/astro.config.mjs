import { defineConfig } from "astro/config"
import cloudflare from "@astrojs/cloudflare"

export default defineConfig({
  output: "server",
  adapter: cloudflare({
    // The site renders no images: no Images binding, no transform endpoint.
    imageService: "passthrough",
  }),
  // The site uses no sessions: no SESSION KV namespace is provisioned.
  session: false,
  compressHTML: true,
  server: { port: 8788 },
})
