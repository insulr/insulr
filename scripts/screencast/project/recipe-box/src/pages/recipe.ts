import type { Recipe } from "../api/recipes";
import { scale } from "../lib/scale";

export async function showRecipe(app: HTMLElement, id: number) {
  const recipe: Recipe = await (await fetch(`/api/recipes/${id}`)).json();
  const scaled = scale(recipe, 4);
  app.innerHTML = `<h1>${scaled.title}</h1>`;
}
