import { defineConfig, type DefaultTheme } from "vitepress";
import { checkDemos } from "./check-demos.ts";
import { writeLlms } from "./llms.ts";

const repo = "https://github.com/insulr/insulr";

const guide: DefaultTheme.SidebarItem[] = [
  {
    text: "Getting started",
    items: [
      { text: "What is Insulr", link: "/guide/" },
      { text: "Install", link: "/guide/install" },
      { text: "First steps", link: "/guide/first-steps" },
      { text: "Keyboard and screen reader", link: "/guide/accessibility" },
      { text: "Common questions", link: "/guide/faq" },
    ],
  },
  {
    text: "Panes and tabs",
    items: [
      { text: "Panes", link: "/guide/panes" },
      { text: "Tabs", link: "/guide/tabs" },
      { text: "Layouts", link: "/guide/layouts" },
      { text: "Finding your way", link: "/guide/navigation" },
    ],
  },
  {
    text: "Kinds of pane",
    items: [
      { text: "Terminals", link: "/panes/terminals" },
      { text: "Browsers", link: "/panes/browsers" },
      { text: "Applications", link: "/panes/applications" },
      { text: "Editors", link: "/panes/editors" },
      { text: "Connections", link: "/panes/connections" },
      { text: "Viewers", link: "/panes/viewers" },
    ],
  },
  {
    text: "Organizing work",
    items: [
      { text: "Workspaces", link: "/guide/workspaces" },
      { text: "Environment", link: "/guide/environment" },
      { text: "Profiles", link: "/guide/profiles" },
      { text: "Windows", link: "/guide/windows" },
    ],
  },
  {
    text: "Automation",
    items: [
      { text: "Agents", link: "/automation/agents" },
      { text: "Scripting", link: "/automation/scripting" },
      { text: "Events", link: "/automation/events" },
    ],
  },
  {
    text: "Keeping track",
    items: [
      { text: "Notifications", link: "/guide/notifications" },
      { text: "Resource usage", link: "/guide/resources" },
      { text: "Preferences", link: "/guide/preferences" },
    ],
  },
];

const reference: DefaultTheme.SidebarItem[] = [
  {
    text: "Reference",
    items: [
      { text: "Keyboard shortcuts", link: "/reference/shortcuts" },
      { text: "insulr", link: "/reference/insulr" },
      { text: "Configuration files", link: "/reference/configuration" },
      { text: "Layout files", link: "/reference/layout-files" },
      { text: "Connection sources", link: "/reference/connection-sources" },
      { text: "Event kinds", link: "/reference/events" },
      { text: "Environment variables", link: "/reference/environment" },
      { text: "Files and directories", link: "/reference/files" },
      { text: "Compatibility", link: "/reference/compatibility" },
    ],
  },
];

const development: DefaultTheme.SidebarItem[] = [
  {
    text: "Development",
    items: [
      { text: "Building and debugging", link: "/development/" },
      { text: "Working on the docs", link: "/development/docs" },
      { text: "Demos", link: "/development/demos" },
      { text: "Translations", link: "/development/translations" },
      { text: "Changing a file format or the protocol", link: "/development/formats" },
      { text: "Threat model", link: "/development/threat-model" },
    ],
  },
];

export default defineConfig({
  title: "Insulr",
  description: "A desktop app for Linux that shows terminals, browsers, editors, and other apps side by side in one window.",
  head: [
    ["link", { rel: "icon", href: "/favicon.ico", sizes: "16x16 32x32 48x48" }],
    ["link", { rel: "icon", type: "image/png", href: "/favicon.png", sizes: "192x192" }],
    ["link", { rel: "icon", type: "image/svg+xml", href: "/logo.svg", sizes: "any" }],
  ],
  appearance: "dark",
  cleanUrls: true,
  sitemap: { hostname: "https://insulr.dev" },
  markdown: { config: checkDemos },
  buildEnd: (site) => writeLlms(site, [...guide, ...reference, ...development]),
  themeConfig: {
    logo: "/logo.svg",
    nav: [
      { text: "Guide", link: "/guide/", activeMatch: "^/(guide|panes|automation)/" },
      { text: "Reference", link: "/reference/shortcuts", activeMatch: "^/reference/" },
      { text: "Development", link: "/development/", activeMatch: "^/development/" },
    ],
    sidebar: {
      "/guide/": guide,
      "/panes/": guide,
      "/automation/": guide,
      "/reference/": reference,
      "/development/": development,
    },
    outline: [2, 3],
    search: { provider: "local" },
    socialLinks: [{ icon: "github", link: repo }],
    editLink: { pattern: `${repo}/edit/main/docs/:path` },
  },
});
