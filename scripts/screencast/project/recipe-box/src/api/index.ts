import type { Plugin } from "vite";
import { recipes } from "./recipes";

export function api(): Plugin {
  return {
    name: "recipe-box-api",
    configureServer(server) {
      server.middlewares.use("/api/recipes", recipes);
    },
  };
}
