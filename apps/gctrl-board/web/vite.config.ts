import { defineConfig } from "vite"
import react from "@vitejs/plugin-react"
import tailwindcss from "@tailwindcss/vite"
import path from "node:path"
import { injectKernelToken } from "./dev-kernel-auth"

export default defineConfig({
  root: path.resolve(__dirname),
  // The Cloudflare Worker serves the SPA from its root.
  base: "/",
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      // shadcn/ui convention — `@/components/ui/...` etc.
      "@": path.resolve(__dirname, "./src"),
    },
  },
  build: {
    outDir: path.resolve(__dirname, "../dist-web"),
  },
  server: {
    port: 4200,
    // Tailnet access (`tailscale serve`) sends the MagicDNS host.
    allowedHosts: [".ts.net"],
    proxy: {
      // The proxy adds the kernel API token; the browser never sees it.
      "/api": {
        target: `http://localhost:${process.env.GCTRL_KERNEL_PORT ?? "4318"}`,
        changeOrigin: true,
        configure: (proxy) => {
          proxy.on("proxyReq", injectKernelToken)
          proxy.on("proxyReqWs", injectKernelToken)
        },
      },
    },
  },
  // SPA fallback — serve index.html for /projects/* routes in production builds
  appType: "spa",
})