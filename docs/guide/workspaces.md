# Workspaces

A workspace holds what belongs to one project: a directory its terminals start in, the environment variables they get, and its tabs. The sidebar lists the workspaces of the [profile](/guide/profiles) shown, and picking one shows its tabs.

<AppDemo frame="workspaces" crop="0 0 640 400" />

Host, above them, is for terminals and browsers outside any workspace.

A workspace's programs run on this computer as you, and see the same files, network, and ports as the rest of your desktop. A workspace has nothing to start or stop.

## Creating a workspace

Click + at the top of the sidebar, then New Workspace… in its menu. Only the name is required, and you can change everything later in the workspace's settings.

| Row | What it sets |
|---|---|
| Name | up to 64 characters, without a `/`, and not starting with `-`, `@`, or `.`. No two workspaces of a profile can have the same name |
| Profile | the profile it's in |
| Source directory | where its panes start, instead of your home directory. If Name is empty, choosing a directory fills it in |
| Terminals connect to | what new terminals run instead of a shell on this computer (see [Terminals that connect elsewhere](#terminals-that-connect-elsewhere)) |
| Color, Icon | how it looks in the sidebar. The icon can be a picture from a file, such as the project's logo |
| Browser profile for new browser panes | Isolated keeps the workspace's cookies and logins to itself. Shared ones are for several workspaces, as [Browsers](/panes/browsers) explains |
| Environment | [variables and secrets](/guide/environment) for its terminals |

The new workspace opens on a terminal, or on its startup layout once you've saved one (see [Layouts](/guide/layouts)).

Insulr writes nothing to the source directory, except a [`.env` file](/guide/environment#writing-a-env-file) if you ask for one.

## Changing a workspace

Right-click its row in the sidebar, or click its ⋮:

| Item | What it does |
|---|---|
| Settings… | shows what you set when you created it. A new directory or connection applies to panes you open from then on |
| Move to Profile | moves it to [another profile](/guide/profiles#moving-a-workspace-to-another-profile) |
| Archive | takes it [out of the sidebar](#archiving) |
| Save Tabs as Startup Layout | has it open with the tabs and panes it has now (see [Layouts](/guide/layouts)) |
| Delete… | [deletes it](#deleting) |

To rename a workspace, close its panes first, then change Name in its settings. Its secrets, browser data, look, and startup layout go with it.

### Archiving

Archive takes a workspace out of the sidebar. Its terminals keep running, and its settings and secrets stay. The row at the end of the list that says how many are archived opens a list of them. Open a workspace there, or find it with [Go To](/guide/navigation), and it's back in the sidebar.

### Deleting

Delete… closes what's open in the workspace and ends what runs there, after asking. Your files stay.

- Remove keeps its browser data and stored secrets, which a new workspace of the same name gets back.
- Delete Everything deletes those too, with its startup layout.

## The sidebar

<kbd>F9</kbd> steps the sidebar through full, compact, and hidden. Compact shows each workspace as its icon, or its initials. While it's hidden, point at the sidebar button in the header bar to see it over the panes. Drag its edge to resize it. Workspace list, on a profile's Window page in Preferences, puts it on the left or the right.

| To | Do this |
|---|---|
| go to a workspace | click it, or press <kbd>Ctrl+Alt+1</kbd> to <kbd>Ctrl+Alt+9</kbd>. Holding <kbd>Ctrl+Alt</kbd> numbers the rows |
| go to Host | press <kbd>Ctrl+Alt+0</kbd> |
| go to the previous or the next | press <kbd>Ctrl+Alt+PgUp</kbd> or <kbd>Ctrl+Alt+PgDn</kbd> |
| reorder them | drag a row above or below another |

[Finding your way](/guide/navigation) has more ways to get to one.

A row's name is bold when a terminal there has shown something new since you last looked. Beside it are marks for the states of its panes, such as an [agent](/automation/agents) that waits for you, and [Notifications](/guide/notifications) explains them.

At the bottom, the Host meter shows this computer's CPU, memory, and disk (see [Resource usage](/guide/resources)).

## Terminals that connect elsewhere

A workspace's terminals can open somewhere else, such as on a machine over ssh or in a container. In its settings, click Choose… beside Terminals connect to, and pick a connection from the list or type a command. Each new terminal in the workspace is then a [connection pane](/panes/connections) that runs it.

- A terminal split from another starts in the same directory there.
- Local Terminal, in the menus of the new tab and split buttons, opens a shell on this computer. While you hold the keys of a split or a new tab, that's <kbd>L</kbd>.
- Keep terminals running, in the settings, is for a machine you reach over ssh. What runs in its terminals carries on when the connection drops or your computer restarts (see [Keeping the shell there](/panes/connections#keeping-the-shell-there)).
- Show the connected machine's usage, in the settings, adds the machine under Host in the sidebar, for connections whose usage Insulr can read (see [Resource usage](/guide/resources)).
- Its browser panes can [go through the connection](/panes/browsers) too, to reach that machine's servers.

## From the command line

```sh
insulr workspace                                              # list them
insulr workspace create app1 --directory ~/src/app1
insulr workspace create box --connection "ssh devbox"         # its terminals run ssh devbox
insulr workspace create billing --profile work                # in another profile
insulr workspace show app1                                    # go to it
insulr workspace directory app1 ~/src/app1-next               # change its directory
insulr workspace connection app1 "docker exec -it app1 bash"  # --clear for a shell here again
insulr workspace connection box --keep there                  # keep its terminals running on devbox
insulr workspace rename app1 shop
insulr workspace archive shop                                 # unarchive puts it back
insulr workspace delete shop                                  # --everything for its browser data and secrets too
```

`rename`, `move`, and `delete` stop if anything is open in the workspace, and say what. With `--yes` they close it first. [insulr](/reference/insulr) has every command and option.
