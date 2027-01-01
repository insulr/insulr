# Environment

A workspace's environment is the variables its terminals get, such as `RUST_LOG` or `GH_TOKEN`. Each value is plain text, a secret that Insulr stores apart, or what a command prints.

## Adding a variable

1. Open the workspace's settings, from its menu in the sidebar.
2. Under Environment, click Add, and give the variable a name.
3. Pick where its value comes from, and fill that in.
4. Click Save.

Terminals you open from then on get it. Turn off Set in new terminals for one that only some terminals should get. Remove takes a variable out, and deletes a secret's stored value.

## Kinds of value

| Its value | Use it for | Where it's kept |
|---|---|---|
| Plain text | what anyone may see, such as `debug` for `RUST_LOG` | in the workspace's settings file |
| A secret, stored apart | passwords, tokens, and keys | in your desktop keyring (see [Where values are kept](#where-values-are-kept)). Its settings never show it again: type a new value to replace it |
| From a command | a value another program keeps, such as `gh auth token` | nowhere. The command runs on this computer each time a terminal starts, and has 30 seconds |

When a secret has no value yet, or a command fails, the terminal doesn't start, and its pane says why.

::: warning
A secret is in the environment of every program that its terminal runs, and any of them can read it. Give a terminal only the secrets it needs.
:::

## Choosing what a terminal gets

A terminal in a workspace with variables has a button in its header with braces around a dot, and the number of variables it got. The button lists the workspace's variables. Tick the ones that this terminal should have and click Apply, which restarts the terminal.

Only shells in the built-in terminal have the button. Connections, editors, application panes, [other terminals](/panes/terminals) such as Kitty, and commands started by layouts or `insulr` get the variables that are set in new terminals. Terminals in Host get none.

A connection hands them to its own program, such as `ssh`, which doesn't pass them on by itself. [Connections](/panes/connections) says how to have it do so.

## Writing a .env file

For tools that read a `.env` file, tick Also write them to a .env file in the same list, and give it a path. A path such as `.env.local` is in the workspace's source directory. Each time the terminal starts, Insulr writes its variables there. It replaces their lines and keeps the rest of the file.

::: warning
The file has the values as plain text, those of secrets too, until you delete it. Add it to `.gitignore`.
:::

Insulr makes the file readable only by you. It refuses a path with `..` in it, a file that's read-only, belongs to another user, or isn't text, and a link that git tracks. The terminal doesn't start then.

## Typing a secret

Type a Secret…, in a terminal's menu, types a secret into the terminal, for a program that prompts for a password. It lists the workspace's secrets and the variables that come from a command, and in Host, those of all the profile's workspaces.

The value goes to whatever is reading the terminal, so check that the prompt is there first. If the tab [synchronizes input](/guide/panes), it goes to every terminal that takes part.

| To | Do this |
|---|---|
| press <kbd>Enter</kbd> after it too | turn on Press Enter after a secret, on a profile's Terminals page in Preferences |
| give it keys | find Type a secret on the Shortcuts page of Preferences |
| have the list open at a prompt, such as sudo's | add a [trigger](/panes/terminals) whose action is Ask for a secret |

## Where values are kept

Secrets are in your desktop keyring, such as GNOME Keyring or KWallet, where its app lists them as `insulr: <workspace> <name>`. While the keyring is locked, it asks for its password when Insulr needs a value.

Without a keyring, they're in `~/.local/share/insulr/secrets/`, as plain text in files that only you can read. They move into the keyring once there is one.

`secret_store` in `~/.config/insulr/config.toml` picks one of the two for every profile:

| Value | Where secrets are |
|---|---|
| `"auto"` | the keyring when there is one, or else files. This is the default |
| `"keyring"` | the keyring only. Without one, you can't store a secret |
| `"file"` | files only |

Restart insulrd, in the main menu, applies a change to it.

Renaming a workspace or moving it to another profile takes its secrets with it. [Deleting it](/guide/workspaces#deleting) keeps them unless you pick Delete Everything. [Layouts](/guide/layouts) never have secrets in them.

## From the command line

In a workspace's terminal, `insulr env` is about that workspace. Anywhere else, add `--workspace NAME`.

```sh
insulr env                                       # list the variables
insulr env create RUST_LOG --value debug         # plain text
insulr env create GH_TOKEN --command "gh auth token"
insulr env create API_KEY --secret               # --off leaves it out of new terminals
insulr env set API_KEY < key.txt                 # store its value
insulr env delete API_KEY
insulr workspace shell app1                      # a shell with app1's variables, in this terminal
insulr workspace shell app1 --env GH_TOKEN --dotenv .env.local
```

[insulr](/reference/insulr) has every option.
