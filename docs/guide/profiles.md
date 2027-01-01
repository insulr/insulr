# Profiles

A profile keeps a set of workspaces and preferences apart from the others, such as one for each workplace and one for your own projects. A window shows one profile at a time, and the panes of the others keep running.

<AppDemo name="profiles" />

Each profile has its own workspaces and Host view, its own look, terminals, browser logins, and other [preferences](/guide/preferences), and a color and an icon to tell it by. Keyboard shortcuts are the same in all of them. Insulr starts with one profile, Default.

## Creating a profile

Click the profile button in the header bar, then New Profile… in its menu.

| Row | What it sets |
|---|---|
| Name | up to 40 characters |
| Preferences | what it starts with: the defaults, or a copy of another profile's. A copy leaves out that profile's colors, icon, and shared browser profiles |
| Color | tints the sidebars and the bars along the top while the profile is shown |
| Accent | the color of selections, the active pane, and buttons such as Create. It's the profile's color unless you pick another |
| Icon | one of Insulr's, or a picture from a file |

The window shows the colors as you pick them. Edit Profile…, in the same menu, changes them later.

## Color and icon

A profile without a color has the desktop's own colors, and one without a color or an accent has the desktop's accent. Panes keep their own colors, except that the built-in terminal's background takes a little of the profile's. Profile color in the background, on the profile's Terminals page in Preferences, sets how much.

## Switching profiles

Pick one in the profile menu, or press <kbd>Ctrl+Alt+Shift+PgUp</kbd> or <kbd>Ctrl+Alt+Shift+PgDn</kbd> for the previous or the next. The window goes to the workspace it last showed in that profile. The menu says how many panes wait for you in each.

To change their order, drag them in the sidebar of Preferences.

## Moving a workspace to another profile

Close the workspace's panes, then pick the profile under Move to Profile in the workspace's menu. Its secrets, browser data, look, and startup layout go with it. A profile that already has a workspace of that name can't take it.

## Deleting a profile

Delete or move the profile's workspaces first. Then pick Delete Profile… in the profile menu, which deletes the profile shown. This closes its Host view, ends what runs there, and deletes its preferences. Its browser data stays, and a new profile with the same name gets it back. You can rename Default, but not delete it.

## From the command line

Each profile has an id, made from its first name: `Acme Corp.` is `acme-corp`. It stays the same when you rename the profile.

A workspace outside the default profile goes by the profile's id, a slash, and its name, such as `work/app1`. That's what `INSULR_WORKSPACE` says in its terminals. `insulr` also takes the name alone while only one profile has a workspace called that.

```sh
insulr profile                                             # list them, with their ids and workspaces
insulr profile create Work
insulr profile show work                                   # go to it
insulr preferences set color teal --profile work           # accent and icon work the same way
insulr preferences set profile_order '["work", "default"]' --app
insulr workspace move billing work                         # it's work/billing from then on
```

[insulr](/reference/insulr) has every option, and [Files and directories](/reference/files) says where each profile's files are.
