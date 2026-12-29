# recipe-box

Recipes, meal plans and a shopping list for the household. A Vite app
with a small JSON API, on port 5173 while you work on it.

## Getting started

```sh
pnpm install
pnpm dev
```

Then open <http://localhost:5173>, or the API's reference at
<http://localhost:5173/api/docs>.

## The API

| Method | Path | What it does |
|--------|------|--------------|
| `GET` | `/api/recipes` | every recipe, newest first |
| `GET` | `/api/recipes/{id}` | one recipe and its ingredients |
| `POST` | `/api/recipes/{id}/ratings` | rates a recipe from 1 to 5 |

`openapi.yaml` describes it, and `pnpm check:api` checks the
handlers against it.

## Scaling a recipe

```ts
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
```
