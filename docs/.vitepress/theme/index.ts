import type { Theme } from "vitepress";
import DefaultTheme from "vitepress/theme";
import AppDemo from "./components/AppDemo.vue";
import Platform from "./components/Platform.vue";
import Platforms from "./components/Platforms.vue";
import Screencast from "./components/Screencast.vue";
import Layout from "./Layout.vue";
import "./custom.css";

export default {
  extends: DefaultTheme,
  Layout,
  enhanceApp({ app }) {
    // An error in a page or component while the build renders it is only
    // printed by default, and the build still succeeds. Thrown, it fails the build.
    if (import.meta.env.SSR) app.config.throwUnhandledErrorInProduction = true;
    app.component("AppDemo", AppDemo);
    app.component("Platform", Platform);
    app.component("Platforms", Platforms);
    app.component("Screencast", Screencast);
  },
} satisfies Theme;
