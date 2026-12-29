import type { Recipe } from "../api/recipes";

export async function listRecipes(app: HTMLElement) {
  const recipes: Recipe[] = await (await fetch("/api/recipes")).json();
  app.innerHTML = recipes.map((r) => `<a href="?recipe=${r.id}">${r.title}</a>`).join("");
}
