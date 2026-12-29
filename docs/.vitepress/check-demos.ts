import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { MarkdownRenderer } from "vitepress";

const docs = fileURLToPath(new URL("..", import.meta.url));

function missingFrame(frame: string): string | undefined {
  return ["svg", "json"]
    .map((extension) => `public/frames/${frame}.${extension}`)
    .find((path) => !existsSync(docs + path));
}

function problem(tag: string): string | undefined {
  const name = /\sname="([^"]*)"/.exec(tag)?.[1];
  const frame = /\sframe="([^"]*)"/.exec(tag)?.[1];
  if (name === undefined) return frame === undefined ? undefined : missingFrame(frame);
  const file = `demos/${name}.json`;
  if (!existsSync(docs + file)) return file;
  const { steps } = JSON.parse(readFileSync(docs + file, "utf8")) as { steps: { frame: string }[] };
  return steps.map((step) => missingFrame(step.frame)).find(Boolean);
}

// Fails the build when a page's <AppDemo> names a demo or a frame with no file.
export function checkDemos(md: MarkdownRenderer) {
  md.core.ruler.push("check-demos", (state) => {
    const html = state.tokens
      .flatMap((token) => [token, ...(token.children ?? [])])
      .filter((token) => token.type === "html_block" || token.type === "html_inline")
      .map((token) => token.content);
    for (const content of html) {
      for (const [tag] of content.matchAll(/<AppDemo\b[^>]*>/g)) {
        const missing = problem(tag);
        if (missing) throw new Error(`${state.env.relativePath}: ${tag} needs ${missing}, which doesn't exist`);
      }
    }
  });
}
