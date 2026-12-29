import type { IncomingMessage, ServerResponse } from "node:http";
import data from "./recipes.json";

export interface Ingredient {
  name: string;
  amount: number;
  unit: string;
}

export interface Recipe {
  id: number;
  title: string;
  minutes: number;
  servings: number;
  tags: string[];
  ingredients: Ingredient[];
}

export function recipes(req: IncomingMessage, res: ServerResponse) {
  const id = Number(req.url?.slice(1));
  const body = id ? data.find((r) => r.id === id) : data;
  res.setHeader("Content-Type", "application/json");
  res.end(JSON.stringify(body ?? { error: "no such recipe" }));
}
