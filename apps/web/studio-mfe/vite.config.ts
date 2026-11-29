import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { federation } from "@module-federation/vite";
import federationConfig from "./module-federation.config";

export default defineConfig({
  plugins: [react(), tailwindcss(), federation(federationConfig)],
  server: { host: "127.0.0.1", port: 4302, strictPort: true, cors: true },
  build: { target: "es2022", sourcemap: true },
});
