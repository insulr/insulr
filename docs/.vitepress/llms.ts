import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { DefaultTheme, SiteConfig } from "vitepress";

const fence = /^\s*(```|~~~)/;
const component = /^\s*<\/?[A-Z][\w-]*(\s[^>]*)?\/?>\s*$/;

function pageFile(path: string): string {
  return path.replace(/\.(md|html)$/, "").replace(/\/$/, "/index").slice(1) + ".md";
}

function copyLink(site: SiteConfig, from: string, target: string): string {
  if (/^(#|[a-z]+:)/i.test(target)) return target;
  const url = new URL(target, `http://docs/${from}`);
  const file = pageFile(url.pathname);
  return site.pages.includes(file) ? `${site.site.base}${file}${url.hash}` : target;
}

function copy(site: SiteConfig, file: string): string {
  const source = readFileSync(join(site.srcDir, file), "utf8").replace(/^---\n[\s\S]*?\n---\n/, "");
  const lines: string[] = [];
  let code = false;
  for (const line of source.split("\n")) {
    if (fence.test(line)) code = !code;
    if (code || fence.test(line)) {
      lines.push(line);
      continue;
    }
    if (component.test(line) || (!line.trim() && !lines.at(-1)?.trim())) continue;
    const snippet = /^<<< @\/(\S+\.(\w+))$/.exec(line);
    if (snippet) lines.push("```" + snippet[2], readFileSync(join(site.srcDir, snippet[1]), "utf8").trimEnd(), "```");
    else lines.push(line.replace(/\]\(([^)\s]+)/g, (_, target) => `](${copyLink(site, file, target)}`));
  }
  return lines.join("\n").trim();
}

function summary(page: string): string {
  const paragraph = page.split(/\n\s*\n/).find((block) => !/^(#|\||>|[-*+] |\d+\. |```|~~~|:::)/.test(block)) ?? "";
  const text = paragraph
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/`([^`]*)`|<[^>]*>|\*/g, (_, code) => code ?? "")
    .replace(/\s+/g, " ")
    .trim();
  return /^.*?[.!?](?=\s|$)/.exec(text)?.[0] ?? text;
}

// Writes llms.txt, llms-full.txt and a Markdown copy of each page beside its HTML, for agents to read.
export function writeLlms(site: SiteConfig, sidebar: DefaultTheme.SidebarItem[]) {
  const copies = new Map<string, string>();
  for (const file of site.pages) {
    const page = copy(site, file);
    if (!page) continue;
    copies.set(file, page);
    writeFileSync(join(site.outDir, file), page + "\n");
  }
  const index = [`# ${site.site.title}`, "", `> ${site.site.description}`];
  const full: string[] = [];
  for (const group of sidebar) {
    const files = (group.items ?? []).map((item) => item.link ?? "").filter((link) => link.startsWith("/")).map(pageFile);
    if (files.length > 0) index.push("", `## ${group.text}`, "");
    for (const file of files) {
      const page = copies.get(file) ?? "";
      const title = /^# (.+)$/m.exec(page)?.[1];
      if (!title) throw new Error(`${file} is in a sidebar but has no # title`);
      index.push(`- [${title}](${site.site.base}${file}): ${summary(page)}`);
      full.push(page);
    }
  }
  writeFileSync(join(site.outDir, "llms.txt"), index.join("\n") + "\n");
  writeFileSync(join(site.outDir, "llms-full.txt"), full.join("\n\n---\n\n") + "\n");
}
