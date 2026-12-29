import { defineConfig } from "vite";
import { api } from "./src/api";

export default defineConfig({
  plugins: [api()],
  server: { port: 5173 },
});
