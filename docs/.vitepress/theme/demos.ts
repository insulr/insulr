import { withBase } from "vitepress";

export type Rect = [x: number, y: number, width: number, height: number];

export interface Link {
  to: string;
  tooltip?: string;
  nth?: number;
  rect?: Rect;
  label?: string;
}

export interface Step {
  frame: string;
  id?: string;
  label?: string;
  title?: string;
  hint?: string;
  crop?: Rect;
  links?: Link[];
  keys?: Record<string, string>;
  back?: string;
}

export interface Demo {
  steps: Step[];
}

export interface Tooltip {
  x: number;
  y: number;
  width: number;
  height: number;
  text: string;
}

export interface Frame {
  width: number;
  height: number;
  tooltips: Tooltip[];
}

export const stepId = (step: Step): string => step.id ?? step.frame;

export function targets(step: Step): string[] {
  const all = [...(step.links ?? []).map((link) => link.to), ...Object.values(step.keys ?? {})];
  return step.back ? [...all, step.back] : all;
}

const files = import.meta.glob<Demo>("../../demos/*.json", { eager: true, import: "default" });

export const demos: Record<string, Demo> = {};
for (const [path, demo] of Object.entries(files)) {
  const name = path.slice(path.lastIndexOf("/") + 1, -".json".length);
  const ids = new Set(demo.steps.map(stepId));
  for (const step of demo.steps) {
    for (const to of targets(step)) {
      if (!ids.has(to)) {
        throw new Error(`demos/${name}.json: step "${stepId(step)}" leads to "${to}", which isn't a step`);
      }
    }
  }
  demos[name] = demo;
}

export const frameUrl = (name: string): string => withBase(`/frames/${name}.svg`);

const frames = new Map<string, Promise<Frame>>();

export function loadFrame(name: string): Promise<Frame> {
  let frame = frames.get(name);
  if (!frame) {
    frame = fetch(withBase(`/frames/${name}.json`)).then((response) => {
      if (!response.ok) throw new Error(`frames/${name}.json: ${response.status}`);
      return response.json() as Promise<Frame>;
    });
    frames.set(name, frame);
  }
  return frame;
}
