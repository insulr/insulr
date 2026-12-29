import "./style.css";
import { listRecipes } from "./pages/recipes";
import { showRecipe } from "./pages/recipe";

const app = document.querySelector<HTMLDivElement>("#app")!;
const id = new URLSearchParams(location.search).get("recipe");
id ? showRecipe(app, Number(id)) : listRecipes(app);
