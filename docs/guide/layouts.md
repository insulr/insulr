# Layouts

A layout is a file that says which tabs and panes to open, and what each one runs. A workspace can open with one, such as your dev server beside its page, and you can open others in any workspace when you need them.

## Saving a layout

Set up the tabs and panes you want, then:

- To have the workspace open with the tabs it has now, pick Save Tabs as Startup Layout in the workspace's menu.
- To use one tab again in any workspace, pick Save as Layout… in the tab's menu, and give it a name.

This saves how the panes are arranged, their names and colors, and what each one runs:

| Pane | What is saved |
|---|---|
| Terminal | its directory. The command too, if the terminal was opened to run one, such as with `insulr open terminal -- npm run dev`. What you typed into a shell isn't saved |
| Application, connection | its command |
| Browser | the page's address |
| Viewer, editor | the file or directory it's on |
| A [pane type](/guide/panes#pane-types-of-your-own) | its name |

To have a shell run something as the layout opens, [add it to the file](#writing-one-by-hand) as `type_in`.

## Using a startup layout

A workspace opens on its startup layout, unless its panes were kept from last time, which then come back as they were. Hold <kbd>Shift</kbd> while you open the workspace to skip the layout, such as when one of its commands gets stuck.

Once you've closed its tabs, double-click the workspace in the sidebar to open them again. New Tab from Startup Layout, in its menu, does the same, and Remove Startup Layout has the workspace open on a terminal again.

Host can have a startup layout too. Right-click Host in the sidebar for the same items.

## Opening a named layout

Pick it under New Tab from Layout, in a tab's menu or a new tab button's, or in the [command palette](/guide/navigation). Its tabs open after those already there, and nothing closes.

From a terminal:

```sh
insulr layout                              # list them
insulr layout save dev                     # save this tab as dev
insulr layout apply dev                    # open it here
insulr layout apply dev --workspace app1   # or in another
insulr layout startup save                 # as the startup layout
```

`apply` prints the ids of the terminals it opens, for a [script](/automation/scripting) to use.

## Writing one by hand

Layouts are TOML files in `~/.config/insulr/layouts`, each named after its layout. Startup layouts are in `workspaces/` there. This one is `dev.toml`:

```toml
[[tab]]
name = "dev"

[[tab.pane]]
type_in = "npm run dev"

[[tab.pane]]
split = "right"
kind = "browser"
url = ":5173"

[[tab.pane]]
split = "down"
command = ["claude", "Fix the failing test"]
```

It opens a tab with the dev server on the left, its page on the right, and an agent with a prompt under the page.

`type_in` types the command into a shell, so when you stop it with <kbd>Ctrl+C</kbd>, you're at a prompt. `command` runs without a shell, and the pane closes when the command ends without an error.

[Layout files](/reference/layout-files) has every field. If a file has a mistake, nothing in it opens, and Insulr says which tab and pane to look at.

## Secrets in layouts

Insulr doesn't save a workspace's variables. It also leaves what looks like a secret out of the commands and addresses it saves, such as `--api-key KEY`, `GITHUB_TOKEN=…`, and the password in `https://me:password@example.com`. It goes by the name before the value, so it does save a secret that stands alone or follows an option with one dash, such as `-p`. Look through a layout before you share it.

An agent that [reports what it's doing](/automation/agents) is saved without its prompt, so that it doesn't start the same task again.
