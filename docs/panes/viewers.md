# Viewers

A viewer shows a file beside your terminals: Markdown as GitHub renders it, a CSV file as a table, code with its colors, or an image, video, audio file, or PDF. When the file changes, the viewer shows it again, so you can watch a README as you or an agent write it.

## Opening a file

<kbd>Ctrl</kbd>+click a file's path in a terminal, or run:

```sh
insulr open viewer README.md           # in a new pane
insulr open viewer --reuse README.md   # in the tab's viewer
```

You can also split a pane and press <kbd>V</kbd>, as [Panes](/guide/panes#splitting) describes. The new pane lists files in the directory of the terminal you split, READMEs first.

| To | Do this |
|---|---|
| open the first one | press <kbd>Enter</kbd> |
| find another file in the directory | type a few letters of its path |
| go somewhere else | type a path from `/`, `~`, `./`, or `../`. <kbd>Tab</kbd> fills in the one picked |
| use the desktop's file chooser | click Browse… |

You can also drop a file on the pane. To open another file later, press <kbd>Ctrl+O</kbd>.

Finding a file leaves out hidden ones, and directories such as `node_modules` and `target`. Directories finding a file skips, on a profile's Apps page in Preferences, is the list.

### Editing keys {#editing-keys}

Where you type to find a file, a command, or a connection, a shell's editing keys work, such as <kbd>Ctrl+W</kbd> to delete back to the last slash or space, <kbd>Ctrl+U</kbd> to delete to the start, and <kbd>Alt+B</kbd> to go back a word. <kbd>Ctrl+A</kbd> selects everything.

## What it shows

| File | How it shows |
|---|---|
| Markdown | as on GitHub, with Mermaid diagrams, math, task lists, and alerts |
| CSV and TSV | as a table, with the first row as its header. Commas, semicolons, tabs, or bars can separate the fields. It shows the first 5,000 rows |
| an image | fitted to the pane. Click it to see it at its own size |
| video and audio | in a player. If a file can't be played, your distribution's GStreamer plugins may be missing, such as gst-libav |
| PDF | with a toolbar for its pages, search, and zoom |
| a directory | its files, with its README under them |
| another text file | its text, with line numbers |

Of a Markdown or CSV file over 4 MB, only the start is rendered. Show Source shows the whole file.

A link to another file opens in the same pane, and Back and Forward buttons in the header go between them. A web link opens in a [browser pane](/panes/browsers).

Beside an image, a video, or an audio file, <kbd>Page Up</kbd> and <kbd>Page Down</kbd> show the previous and the next one in the directory. For a video, <kbd>Space</kbd> plays and pauses, and <kbd>←</kbd> and <kbd>→</kbd> go back and on by 5 seconds.

A PDF you've drawn or written on isn't changed. Save, in its toolbar, puts a copy with what you added in your Downloads directory.

## Moving through a page

The keys of less and Vim work on Markdown, tables, directories, and text:

| Keys | What they do |
|---|---|
| <kbd>j</kbd>, <kbd>k</kbd> | scroll down or up by a line |
| <kbd>d</kbd>, <kbd>u</kbd> | scroll by half a page |
| <kbd>Space</kbd>, <kbd>b</kbd> | scroll by a page |
| <kbd>h</kbd>, <kbd>l</kbd> | scroll sideways |
| <kbd>g</kbd>, <kbd>G</kbd> | go to the top or the end |
| <kbd>]]</kbd>, <kbd>[[</kbd> | go to the next or the previous heading |
| <kbd>:</kbd> and a number | go to that line |
| <kbd>/</kbd>, <kbd>?</kbd> | search forward or back. A capital makes it match case |
| <kbd>n</kbd>, <kbd>N</kbd> | go to the next or the previous match |
| <kbd>q</kbd> | close the viewer |

A number before a key repeats it, as in `5j`. <kbd>Ctrl+F</kbd> finds text as [in a browser](/panes/browsers#finding-text-in-a-page), and marks every match.

## Changing how a page looks

These are in the pane's ⋮ menu, and change that pane alone:

| Command | Keys | What it does |
|---|---|---|
| Show Source | <kbd>Alt+U</kbd> | shows the text of a Markdown, CSV, or TSV file, or renders it again |
| Wrap Long Lines | <kbd>Alt+Z</kbd> | wraps long lines of code, instead of scrolling sideways |
| Full Width | <kbd>Alt+W</kbd> | fills the pane, instead of stopping at 980 pixels |
| Reload | <kbd>F5</kbd> | loads the file again |

The Viewer group on a profile's Apps page in Preferences sets what new viewers start with. It also has Page width, and Smooth scrolling.

## Editing the file {#editor-and-viewer}

<kbd>Alt+Shift+E</kbd> switches the pane to an [editor](/panes/editors) on the file, and the same keys switch back. In the menus these are Edit in an Editor and View in a Viewer. The editor keeps running while you view, with changes you haven't saved.

To open the file in another app, press <kbd>Ctrl+Shift+O</kbd>.

## Sharing a page

Export as HTML…, or <kbd>Ctrl+S</kbd>, saves the page as one file, with its diagrams and images in it. Export as PNG… saves a picture of the whole page. Both are in the ⋮ menu, and neither is for PDFs.

To hand part of a page to an agent, select it and pick Send Selection to a Terminal…, as [from a terminal](/panes/terminals#sending-a-selection).

## Rendering with GitHub

Insulr renders Markdown itself, on your computer. Render with GitHub, in the ⋮ menu, sends the file to GitHub instead, and shows what GitHub makes of it, with `#123` and `@user` linked.

::: warning
The text of each Markdown file that the pane shows then goes to GitHub.
:::

GitHub renders 60 files an hour, or 5,000 when you've signed in with `gh auth login` or have `GH_TOKEN` or `GITHUB_TOKEN` set. When it can't, the pane says why and shows Insulr's own rendering.

To have new viewers start with it, set Markdown renderer to GitHub, on a profile's Apps page in Preferences.

## Using another viewer

To open PDFs in Zathura, say, pick Other for Viewer, on the same page. Give the command, `zathura`, and the file types it's for, `pdf`. The built-in viewer shows the rest. Leave the types empty to use the command for every file.

The command runs in an [application pane](/panes/applications), or in a terminal with Viewer runs in a terminal on, for one such as `glow`.

## Files you don't trust

A viewer runs no scripts from the files it shows, and a page opens a web address only when you click it. Images from the web that a Markdown file links to are loaded as you view it, so whoever has them on their server can see that.
