# Browsers

A browser pane shows web pages beside your terminals. Each workspace has its own cookies and logins, so two projects can be signed in to one site as different people, and links in a workspace's terminals open in its browser.

This page is about the built-in browser, which uses WebKit. You can also have panes run [Firefox, Chromium, or another browser](#using-firefox-chromium-or-another-browser).

## Opening a page

Split a pane and press <kbd>B</kbd>, as [Panes](/guide/panes#splitting) describes, or press <kbd>Ctrl+Shift+B</kbd> for a browser in a new tab. <kbd>Ctrl+L</kbd> goes to the address bar, which takes:

| What you type | What opens |
|---|---|
| `example.com/docs` | the page |
| `:5173` or `:5173/api` | that port on this computer, such as a dev server |
| words | a search |
| `g`, `gh`, or `w`, then words | a search of Google, GitHub, or Wikipedia |

Search engine, on a profile's Browsers page in Preferences, picks where words go.

The command palette has Open :3000 for each port that something in the workspace listens on.

Browser panes don't come back after you quit Insulr, as terminals do. Your logins do.

## Links from terminals

<kbd>Ctrl</kbd>+click a web address in a terminal, and it opens in a browser pane of that tab, or in a new one beside the terminal. With <kbd>Shift</kbd> too, it opens in your desktop's browser.

Pages that programs open go to the workspace's browser as well, such as the sign-in of `gh auth login`. Two settings, on a profile's Browsers page in Preferences, turn that off for terminals you open afterwards:

| Setting | Which programs it's for |
|---|---|
| Workspace terminals open pages in the workspace's browser | those that read `BROWSER`, and so most command-line tools |
| Workspace terminals have Insulr's xdg-open | those that run `xdg-open` |

To open a page yourself from a terminal:

```sh
# in a new pane beside this one
insulr open browser :5173

# in a browser pane that's there, or else in a new one
insulr open browser --reuse https://example.com
insulr open browser --reuse docs/index.html
```

## Tabs

A browser pane has tabs of its own. The button beside the address bar shows them along the top, down the left or right side as a tree, or not at all. In the tree, a tab can be under another, and a link that opens a new tab puts it under the page it came from.

| Keys | What they do |
|---|---|
| <kbd>Ctrl+T</kbd> | open a tab at the end |
| <kbd>Ctrl+.</kbd> | open one under this one |
| <kbd>Ctrl+,</kbd> | open one beside this one |
| <kbd>Ctrl+E</kbd> | open one beside this one, in a [temporary container](#logins-and-cookies) |
| <kbd>Ctrl+W</kbd> | close the tab. Closing the last one closes the pane |
| <kbd>Ctrl+Shift+PgUp</kbd>, <kbd>Ctrl+Shift+PgDn</kbd> | go to the previous or the next tab |
| <kbd>Ctrl+1</kbd> to <kbd>Ctrl+9</kbd> | go to one of the first nine tabs |
| <kbd>Ctrl+F</kbd> | [find text](#finding-text-in-a-page) in the page |
| <kbd>Ctrl+=</kbd>, <kbd>Ctrl+-</kbd>, <kbd>Ctrl+0</kbd> | zoom in, zoom out, or reset it |
| <kbd>Ctrl+Shift+I</kbd> | open the web inspector |

If you'd rather have each page in a pane of Insulr's, change Tabs, under Built-in browser on a profile's Browsers page in Preferences. With Off, a new page opens in a tab of the workspace, and with Stack, in a pane [stacked](/guide/panes#stacks) on the one it came from.

## Logins and cookies

The lock button beside the address bar picks the browser profile of the tab, which is where its cookies and logins are kept:

| Browser profile | Who shares it |
|---|---|
| Isolated | this workspace alone. New panes start in it |
| Shared | every workspace of the Insulr [profile](/guide/profiles) that picks it, so you sign in once |
| one you name | as Shared, but apart from it, such as one for a customer's accounts |
| Private | every private tab of the Insulr profile, in any workspace. It's forgotten when Insulr quits |
| Temporary container | that tab and those opened from it. It's forgotten when the last of them closes |

Picking one loads the page again in it, and new tabs of the pane follow.

New Shared Browser Profile…, in the same menu, makes one with a name. To have the workspace's new browser panes start in the one you picked, tick Default for new browsers in app1, which has your workspace's name in place of app1.

Forget, under Built-in browser profiles on the Browsers page in Preferences, takes a named one off the list. Its data stays on disk, where [Files and directories](/reference/files) says.

## Finding text in a page

<kbd>Ctrl+F</kbd> finds what you type, marks every match, and counts them. <kbd>Enter</kbd> goes to the next match, <kbd>Shift+Enter</kbd> to the previous one, and <kbd>Escape</kbd> closes the bar. The Aa button matches case.

A page that has a find of its own, such as an online editor, gets <kbd>Ctrl+F</kbd> instead. <kbd>Ctrl+Shift+F</kbd> opens Insulr's bar there too.

## Downloads

Files go to your Downloads directory on this computer, also when the workspace's terminals are on another machine. A toast says when one is done, and shows it in your file manager.

A download goes on when you close its tab. Quitting Insulr stops it.

## What pages can't use

The built-in browser gives pages no camera, microphone, screen, location, or notifications, and they can't read your clipboard. For a video call, open the page in your desktop's browser: Open in Your Browser, in the menu beside the address bar.

A video that goes fullscreen fills the screen. Turn on Fullscreen Within the Pane, in the pane's ⋮ menu, to have it fill only the pane.

## Browsing through a connection

In a workspace whose terminals [connect to another machine](/guide/workspaces#terminals-that-connect-elsewhere), the browser can go through that machine too. `:5173` is then a dev server there. This works for SSH hosts and Docker Sandboxes, and for [connection sources](/reference/connection-sources) of your own that say how to do it.

Only tabs in the Isolated browser profile go through the machine, for every page they open. The others go straight out. While the tunnel starts, those tabs reach nothing, and load their pages once it's up. If it stops, or isn't up within 20 seconds, a toast says so, and they go straight out too, until you open another browser pane.

`ssh` can't ask for a password here, so you need a key that it can use by itself.

::: warning
While the tunnel runs, other users of this computer can use it too, and reach what that machine reaches.
:::

Browse through a workspace's connection, on a profile's Browsers page in Preferences, turns this off.

## Letting agents use a pane

Let Agents Use This Pane, in the pane's ⋮ menu, lets agents in the workspace's terminals read the page, click, type, and take screenshots. The page is signed in as you, so an agent can do there what you can. An icon in the pane's header shows that it's on, and clicking the icon turns it off.

It's off until you turn it on, for one pane at a time. Agents can use every browser pane, on a profile's Browsers page in Preferences, allows it for all of them. An agent can also ask you for a pane, and only you can answer. [Agents](/automation/agents) has the commands they use.

## Using Firefox, Chromium, or another browser

Browser, at the top of a profile's Browsers page in Preferences, picks what browser panes run: Built-in, Firefox, Chromium, or Other with a command such as `brave`. The browser then runs in an [application pane](/panes/applications#browser-profiles), with its own tabs, keys, and extensions. Links from terminals open as tabs in it.

By default Insulr gives it a browser profile for each workspace, apart from the one you use on the desktop. What this page says about tabs, logins, connections, and letting agents in is about the built-in browser only, except that you can let agents take screenshots of any browser.
