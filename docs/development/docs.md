# Working on the docs

This site is built with [VitePress](https://vitepress.dev) from the `docs` directory, where these run:

| Command | What it does |
|---|---|
| `pnpm install` | installs VitePress, oxlint, and what checks the types |
| `pnpm dev` | serves the site and reloads it as files change |
| `pnpm build` | builds the site into `.vitepress/dist` |
| `pnpm preview` | serves the built site |
| `pnpm lint` | runs oxlint over the theme and config |
| `pnpm typecheck` | checks the types in the theme and config |
| `pnpm run deploy` | builds the site and deploys it to insulr.dev |

## Where things are

| Path | What's in it |
|---|---|
| `index.md` | the home page |
| `guide/`, `panes/`, `automation/` | the guide, which shares one sidebar |
| `reference/` | every command, shortcut, setting, file, and variable |
| `development/` | these pages |
| `demos/` | what each [demo](./demos) shows, as JSON |
| `install/` | the commands that install Insulr on each system, which `scripts/check-install.sh --write` writes from `public/install.sh` |
| `public/install.sh` | the script behind `curl -fsSL https://insulr.dev/install.sh \| sh` |
| `public/frames/` | the captures of the app that demos show |
| `public/screencast-light.webp`, `public/screencast-dark.webp` | the first frame of the home page's recording in each theme, to show until its video plays. [`scripts/screencast`](./demos#the-screencast) makes them, and the recordings, which [aren't in git](#recordings) |
| `.vitepress/config.ts` | the navigation bar and the sidebars |
| `.vitepress/check-demos.ts` | the build's check that each demo a page names has its files |
| `.vitepress/llms.ts` | the build step that writes `llms.txt`, `llms-full.txt`, and the pages' Markdown copies |
| `.vitepress/theme/` | the theme |
| `wrangler.jsonc` | the Cloudflare Worker that serves the site |
| `public/_redirects`, `public/_headers` | where the Worker sends `/download`, and the headers it adds |

The theme is VitePress's default, with these additions:

| File in `.vitepress/theme` | What it adds |
|---|---|
| `custom.css` | the colors of the app's icon, and `<kbd>` as a keycap |
| `Layout.vue` | the notice on a page that's [an outline](#outlines) |
| `components/AppDemo.vue` | [demos](./demos) |
| `components/Screencast.vue` | the home page's recording |
| `components/Platforms.vue` | [a choice of system](#a-choice-of-system) |

The site starts in the dark theme, whatever the system's is.

For agents, the build also puts `llms.txt` in `.vitepress/dist`, a list of the pages in the sidebars' order with the first sentence of each, and `llms-full.txt`, with all of them in one file. Each page's Markdown goes beside its HTML, as `guide/install.md` beside `guide/install.html`, without frontmatter or components and with its links to other pages pointing at their copies.

## Adding a page

Create the Markdown file, then add it to a sidebar in `.vitepress/config.ts`. VitePress builds a page that no sidebar lists, but nothing links to it, and `llms.txt` leaves it out. `llms.txt` shows a page's first sentence, so have that say what the page is about.

The build fails on a link to a page that isn't there. It doesn't check the heading a link goes to.

Write keys as `<kbd>Ctrl+Alt+R</kbd>`, which shows as <kbd>Ctrl+Alt+R</kbd>.

Put a comma before the last item of a list of three or more, as in "terminals, browsers, and apps".

## A choice of system

`<Platforms>` has a button for each `<Platform>` in it, and shows what's in the one that's picked. `<<<` puts in a file's commands:

```md
<Platforms>
<Platform name="Debian">

On Debian 13:

<<< @/install/debian.sh

</Platform>
<Platform name="Fedora">

On Fedora 44 and 45:

<<< @/install/fedora.sh

</Platform>
</Platforms>
```

<Platforms>
<Platform name="Debian">

On Debian 13:

<<< @/install/debian.sh

</Platform>
<Platform name="Fedora">

On Fedora 44 and 45:

<<< @/install/fedora.sh

</Platform>
</Platforms>

The pages' Markdown copies have every system's text, one after another, so say in each which system it's for.

## Outlines

A page with `stub: true` in its frontmatter has headings and no text yet, and shows a notice saying so. Remove the line once the page is written. This lists the pages still to write:

```sh
grep -rl --include='*.md' --exclude-dir=node_modules '^stub: true' docs
```

## Deploying

insulr.dev is a Cloudflare Worker that serves the built site and nothing else. `.github/workflows/site.yml` deploys it when a push to `main` changes `docs/`, only in the repository `insulr/insulr`, with the secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`. `pnpm run deploy` does the same from here, once `pnpm exec wrangler login` has signed in.

`pnpm exec wrangler dev` serves the built site as the Worker does, with its redirects and headers.

### Recordings

The home page's videos and `screencast.svg`, which the README embeds from insulr.dev, aren't in git. The workflow takes them from the files of the release tagged `recordings`. Replace them there after making new ones, and deploy the site again, as an upload doesn't:

```sh
gh release upload recordings docs/public/screencast.svg docs/public/screencast-*.mp4 --clobber
gh workflow run site.yml
```

`pnpm run deploy` takes them from `docs/public`, so fetch them first in a checkout that hasn't made them. Without `screencast.svg` on the site, the README has no picture:

```sh
gh release download recordings --pattern 'screencast*' --dir docs/public
```
