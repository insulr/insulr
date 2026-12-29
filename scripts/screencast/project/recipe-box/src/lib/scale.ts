import type { Recipe } from "../api/recipes";

export function scale(recipe: Recipe, servings: number): Recipe {
  const factor = servings / recipe.servings;
  return {
    ...recipe,
    servings,
    ingredients: recipe.ingredients.map((i) => ({
      ...i,
      amount: i.amount * factor,
    })),
  };
}
