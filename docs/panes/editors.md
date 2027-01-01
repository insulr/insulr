# Editors

An editor pane runs your text editor, such as Neovim or VS Code, on the project's directory. Files that you <kbd>Ctrl</kbd>+click in a terminal can open in it, at the right line.

Split a pane and press <kbd>E</kbd>, as [Panes](/guide/panes#splitting) describes. The editor opens on the directory of the terminal you split, or else on the workspace's.

## Choosing the editor

Editor, on a profile's Apps page in [Preferences](/guide/preferences), lists those you have installed. Until you pick one, Insulr runs what `$VISUAL` or `$EDITOR` names, or else the first of these that you have:

| Editor | Runs in | Files open in the same pane |
|---|---|---|
| Neovim | a terminal | yes |
| Vim, Helix, Emacs, Micro, Nano | a terminal | no, each in a new one |
| VS Code, VSCodium, Zed | an [application pane](/panes/applications) | yes |
| GNOME Text Editor | an application pane | no, each in a new one |

For another editor, pick Other and give its command, which gets the directory after it. Turn on Editor runs in a terminal if it's a terminal program.

A terminal editor runs in the terminal that you [picked in Preferences](/panes/terminals#using-ghostty-kitty-alacritty-or-another-terminal). The pane closes when you quit the editor, and closing the pane asks first.

## Opening files

<kbd>Ctrl</kbd>+click a file and a line in a terminal, such as `src/main.rs:42` in a compiler's output. It opens in an editor pane of the tab, if there's one that takes files, or else in a [viewer](/panes/viewers).

From the command line:

```sh
insulr open editor src/main.rs              # in a new editor pane
insulr open editor --reuse src/main.rs:42   # in yours, at a line
insulr open editor --reuse +42 src/main.rs  # the same
```

<kbd>Alt+Shift+E</kbd> switches between an editor and a [viewer](/panes/viewers#editor-and-viewer) on the same file, such as to see how your Markdown looks.

## Using it for git commit

Turn on Workspace terminals edit files in an editor pane, on the Apps page in Preferences. In terminals that you open afterwards, `git commit`, `crontab -e`, and other programs that start your editor then open the file in a pane beside the terminal, and wait until you close it. It's off to begin with. If your shell's startup files set `EDITOR`, they win.

To do it for one program, give it this editor:

```sh
GIT_EDITOR="insulr open editor --reuse --wait" git commit
```

To abandon a commit in Vim or Neovim, quit with `:cq`.

## Settings and sign-ins of VS Code and Zed

VS Code, VSCodium, and Zed run apart from the one on your desktop, with sign-ins and recent directories for each workspace. They use your own settings, keybindings, tasks, and snippets, and a change in one applies to all. VS Code and VSCodium also share your extensions, while Zed's are installed for each.

Editor data directory, on the Apps page in Preferences, changes that:

| Choice | Which panes share sign-ins |
|---|---|
| Per workspace | those of one workspace. This is the default |
| Per profile | those of every workspace in the profile |
| Default | all of them, with the editor on your desktop |

The Profile switch on an application pane's launcher picks it for one pane.

With Default, only one instance can run at a time. While the editor is open on your desktop, the pane says so and doesn't start another.
