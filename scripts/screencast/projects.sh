#!/bin/bash
# Makes the projects of the screencast and the docs' frames in a home's
# src: recipe-box from PROJECT_DIR, with a history and changes for `git
# status` to show, billing-api with a history, the blog from PROJECT_DIR
# with its posts' history, the rest of PROJECT_DIR's projects as they are,
# and the other workspaces' directories. Their package.json files are kept as
# package.json.in, as GitHub would warn about dependencies nothing installs.
#
#   projects.sh PROJECT_DIR HOME

set -euo pipefail
projects=$(cd "$1" && pwd)
home=$2
# The same commits every run, whatever the git configuration here.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Dev GIT_AUTHOR_EMAIL=dev@example.com GIT_COMMITTER_NAME=Dev GIT_COMMITTER_EMAIL=dev@example.com

commit() {
    GIT_AUTHOR_DATE=$1 GIT_COMMITTER_DATE=$1 git commit -q -m "$2"
}

dir=$home/src/recipe-box
mkdir -p "$dir"
cp -r "$projects/recipe-box/." "$dir/"
cd "$dir"
mv package.json.in package.json
git init -q -b main
git add package.json index.html vite.config.ts .gitignore src/main.ts src/style.css
commit "2026-11-02T10:12:00+10:00" "Start recipe-box with Vite"
git add src/api src/pages/recipes.ts
commit "2026-11-04T16:40:00+10:00" "List recipes from the API"
git add src/lib src/pages/recipe.ts
commit "2026-11-09T09:05:00+10:00" "Scale a recipe to any number of servings"
git add openapi.yaml README.md
commit "2026-11-16T14:21:00+10:00" "Describe the API in openapi.yaml"
git checkout -q -b ratings

# Work on ratings, part staged.
cat >>openapi.yaml <<'YAML'
  /api/recipes/{id}/ratings:
    post:
      summary: Rates a recipe from 1 to 5
YAML
git add openapi.yaml
sed -i 's/^  tags: string\[\];$/&\n  rating?: number;/' src/api/recipes.ts
sed -i 's/^  app.innerHTML = .*/  app.innerHTML = `<h1>${scaled.title}<\/h1><p>${"★".repeat(recipe.rating ?? 0)}<\/p>`;/' src/pages/recipe.ts
cat >src/api/ratings.ts <<'TS'
import type { IncomingMessage, ServerResponse } from "node:http";

const ratings = new Map<number, number[]>();

export function rate(id: number, stars: number) {
  ratings.set(id, [...(ratings.get(id) ?? []), Math.min(5, Math.max(1, stars))]);
}

export function ratingsOf(req: IncomingMessage, res: ServerResponse) {
  const id = Number(req.url?.split("/")[1]);
  res.setHeader("Content-Type", "application/json");
  res.end(JSON.stringify(ratings.get(id) ?? []));
}
TS

# The Work profile's billing-api, with a history to show.
dir=$home/src/billing-api
mkdir -p "$dir"
cd "$dir"
git init -q -b main
day=1
for message in "Start billing-api" "Add invoices and their line items" "Charge cards through the payments queue" \
    "Retry failed charges with backoff" "Send receipts by email" "Add credit notes" \
    "Export invoices as CSV" "Round tax per line, not per invoice"; do
    echo "$message" >>CHANGES
    git add CHANGES
    commit "2026-10-$(printf %02d $((day * 3)))T11:00:00+10:00" "$message"
    day=$((day + 1))
done

# The Writing profile's blog, with posts and their history.
dir=$home/src/blog
mkdir -p "$dir"
cp -r "$projects/blog/." "$dir/"
cd "$dir"
git init -q -b main
git add README.md posts/a-year-of-dotfiles.md
commit "2026-10-12T20:30:00+10:00" "A year of dotfiles"
git add posts/notes-on-terminals.md
commit "2026-10-26T21:05:00+10:00" "Notes on terminals"
git add posts/one-window-many-projects.md
commit "2026-11-19T22:40:00+10:00" "Draft: one window, many projects"

for project in "$projects"/*/; do
    name=$(basename "$project")
    if [ ! -e "$home/src/$name" ]; then
        cp -r "$project" "$home/src/$name"
        if [ -e "$home/src/$name/package.json.in" ]; then
            mv "$home/src/$name/package.json.in" "$home/src/$name/package.json"
        fi
    fi
done
for name in infra talks newsletter chess-engine shelf; do
    mkdir -p "$home/src/$name"
done
