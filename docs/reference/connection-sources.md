# Connection sources

A connection source is a command that lists machines, containers, or anything else to open a shell in, and says how to connect to each. [Connection panes](/panes/connections) list what a profile's sources print. This page is for changing the built-in sources and writing your own.

The sources and saved connections are in `~/.config/insulr/profiles/<id>/connections.toml`. Sources…, in a connection pane, and the Connections page of Preferences change them in the window. This adds a source by hand:

```toml
[[source]]
title = "Compose services"
list = "docker compose ps --format '{{.Service}}\t{{.State}}'"
name = "{1}"
status = "{2}"
command = "docker compose exec {1} sh"
```

[`insulr connection list`](/reference/insulr#insulr-connection-list) prints what the sources list, and says why one fails. More [examples](#examples) are at the end.

A connection pane shows the sources in the file's order, then the built-in ones that aren't in it. While the file has a mistake, such as an unknown field, the pane says what it is and Insulr saves nothing to the file. Insulr doesn't keep comments in it.

## Saved connections

Each `[[connection]]` is a saved connection. <kbd>Ctrl+E</kbd>'s dialog in a connection pane has the same fields.

| Field | Default | What it is |
|---|---|---|
| `name` | required | the connection's name |
| `command` | required | the command line, which sh runs. It can have `{env}`, `{shell}`, and `{login-shell}` |
| `detail` | its command | what shows under its name |
| `color` | none | the color of its panes' headers: a color's name, such as `teal`, or `#rrggbb` |
| `env` | none | what `{env}` gives for each variable, such as `-e {name}` |
| `shells` | `login zsh bash` | the shells that `{shell}` and `{login-shell}` try |
| `keep` | `here` | where its shells are [kept](/panes/connections): `"here"`, on this computer, or `"there"`, on the machine it reaches |
| `file_links`, `remote_sh`, `tunnel`, `forward`, `waypipe`, `sound` | those of the source whose command it matches | as for a [source](#sources) |

## Sources

Each `[[source]]` is a source. All fields are text but `report`, `sound`, and `enabled`, which are `true` or `false`, and `list_timeout_seconds`, a number.

| Field | Default | What it is |
|---|---|---|
| `builtin` | none | the [built-in source](#built-in-sources) that this one changes |
| `title` | none | the heading over its connections |
| `list` | none | the command that lists them, a line for each, up to 1,000 |
| `name` | the whole line | a [template](#templates) for the connection's name |
| `detail` | none | a template for what shows under the name |
| `status` | none | a template for what shows at the end of the row |
| `command` | none | a template for the command that connects |
| `env` | none | what `{env}` in the command gives for each variable, such as `-e {name}` |
| `shells` | `login zsh bash` | the shells `{shell}` and `{login-shell}` try, with spaces between |
| `icon` | `utilities-terminal-symbolic` | a symbolic icon's name |
| `report` | `true` | the shell reports its [usage](/guide/resources) to the pane |
| `remote_sh` | none | a template for a command that [runs sh there](#commands-there-and-tunnels) |
| `tunnel` | none | a template for a command that [keeps a SOCKS proxy](#commands-there-and-tunnels) |
| `forward`, `waypipe` | none | how [programs there](#programs-on-the-machine) show their windows here |
| `sound` | `false` | programs there play their sound here |
| `host` | none | a template for what ssh calls the machine, for Insulr there to [keep the shells](/panes/connections) |
| `file_links` | the profile's | what <kbd>Ctrl</kbd>+click on a file's path does: `"ask"`, `"fetch"` a copy, open the path `"here"`, or `"copy"` it |
| `list_timeout_seconds` | `15` | how long `list` may take, up to 600 |
| `enabled` | `true` | the source is on |

`list` and `command` run in sh, on the machine where the workspace's terminals run.

## Built-in sources

| `builtin` | Title | What it lists |
|---|---|---|
| `ssh` | SSH hosts | the `Host` names in `~/.ssh/config` and the files it includes, without patterns |
| `docker` | Docker containers | running containers |
| `podman` | Podman containers | running containers |
| `sbx` | Docker Sandboxes | sandboxes, stopped ones too, while sandboxd runs |
| `kubernetes` | Kubernetes pods | running pods in every namespace of kubectl's current context |
| `shells` | Shells on this computer | your login shell, and the others in `/etc/shells` that are for typing in |

To change one, write a `[[source]]` with its `builtin` id and the fields that differ. An empty text keeps the built-in's. The same id can be there more than once, for copies with changes of their own.

Each line has these fields, for your templates:

| `builtin` | Fields | `detail` | `status` | `command` |
|---|---|---|---|---|
| `ssh` | host, `user@hostname:port` | `{2}` | none | `ssh -t {env} {1} {login-shell}` |
| `docker` | name, image, status | `{2}` | `{3}` | `docker exec -it {env} {1} {shell}` |
| `podman` | name, image, status | `{2}` | `{3}` | `podman exec -it {env} {1} {shell}` |
| `sbx` | name, agent, status, workspace | `{2}, {4}` | `{3}` | `sbx exec -it {env} {1} {shell}` |
| `kubernetes` | pod, namespace | `{2}` | none | `kubectl exec -it -n {2} {1} -- {shell}` |
| `shells` | name, path, `your login shell` for that one | `{2}` | `{3}` | `SHELL={2} exec {integration}{2} {login}` |

| `builtin` | `env` | `remote_sh` | `tunnel` |
|---|---|---|---|
| `ssh` | `-o SendEnv={name}` | `ssh -T -o BatchMode=yes {1} sh` | `ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -D 127.0.0.1:{port} {1}` |
| `docker` | `-e {name}` | `docker exec -i {1} sh` | none |
| `podman` | `-e {name}` | `podman exec -i {1} sh` | none |
| `sbx` | `-e {name}` | `sbx exec -i {1} sh` | as `ssh` has, to `{1}.sbx` through `sbx ssh proxy` |
| `kubernetes` | none | `kubectl exec -i -n {2} {1} -- sh` | none |
| `shells` | none | none | none |

Every `name` is `{1}`. `ssh` also has `{1}` as its `host`, and `ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -R {remote}:{local} {1}` as its `forward`.

`ssh` has no `list`: Insulr reads `~/.ssh/config` itself, unless you give it one. The commands that list Docker, Podman, Docker Sandboxes, and Kubernetes are:

```sh
# docker, and podman with podman in its place
docker ps --format '{{.Names}}\t{{.Image}}\t{{.Status}}'

# sbx, whose JSON Insulr reads. A list of your own can print that, or lines
sbx daemon status --json 2>/dev/null | grep -q '"status": *"running"' || exit 0; sbx ls --json

# kubernetes
kubectl config current-context >/dev/null 2>&1 || exit 0; kubectl get pods --all-namespaces --field-selector=status.phase=Running --request-timeout=5s -o jsonpath='{range .items[*]}{.metadata.name}{"\t"}{.metadata.namespace}{"\n"}{end}'
```

## Templates

A line's fields are separated by tabs, or by spaces when it has no tabs.

| Placeholder | Where | What it becomes |
|---|---|---|
| `{}` | any template | the whole line |
| `{1}`, `{2}`… | any template | that field, or nothing when the line has no such field |
| `{2..}` | any template | that field and those after it |
| `{r}`, `{r1}`, `{r2..}` | any template | the same, without quotes |
| `{env}` | `command` | the source's `env` for each of the workspace's default variables |
| `{name}` | `env` | the variable's name |
| `{shell}` | `command` | the first of the source's `shells` that's there |
| `{login-shell}` | `command` | the same as a login shell, quoted for a program that passes on one line, as ssh does |
| `{login}` | `command` | `-l` while Login shells is on |
| `{integration}` | `command` | what starts a shell on this computer with [shell integration](/panes/terminals), while that's on |
| `{port}` | `tunnel` | the port for the proxy |
| `{local}`, `{remote}` | `forward` | the sockets to join |

In a command, each value is quoted for the shell, unless its placeholder starts with `r`. A value that starts with `-` would be taken for an option, so its line is left out and the pane says so. `--name={1}` is fine.

Other text in braces stays as it is, so `awk '{print $1}'` needs no escaping.

### Variables

With `env = "-e {name}"`, `{env}` becomes `-e GH_TOKEN -e NPM_TOKEN` in a workspace with those two default variables. The command finds their values in its own environment, so they don't show on its command line. [Connections](/panes/connections) says what ssh and Kubernetes need for variables to arrive.

### Shells

`login` is the account's own shell there. `login zsh bash` tries that, then zsh, then bash, and then sh. A login shell that's a plain sh is passed over.

## Commands there and tunnels

`remote_sh` runs sh on the machine and reads what to run from its input. Insulr uses it to show the machine's [usage](/guide/resources), to copy [files you paste](/panes/connections) there, and to run [programs](#programs-on-the-machine).

`tunnel` keeps a SOCKS proxy on `127.0.0.1:{port}` through the machine, until it's stopped. The [browser](/panes/browsers) of a workspace that connects to the machine goes through it.

A command you type, such as `ssh devbox`, gets these from the first source whose command it matches.

## Programs on the machine

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

An [application pane](/panes/applications) can show a program that runs on the machine. It takes `remote_sh`, and waypipe on both machines. These say how:

| Field | What it does |
|---|---|
| `forward` | forwards the socket `{remote}` there to the socket `{local}` here, until it's stopped. Without it, the windows go through `remote_sh`, which needs python3 or perl there |
| `waypipe` | options for waypipe, such as `-c zstd` to compress more or `--video` to send video. `--drm-node` goes to the other machine only, and `--secctx` to this one only. Without `--no-gpu` or `--drm-node`, Insulr picks what the machine's graphics card can do |
| `sound` | with `true`, programs there play sound here. They can also record from this computer's microphone |

## Examples

A saved connection:

```toml
[[connection]]
name = "Database console"
command = "ssh -t prod psql app"
```

ssh into tmux. As this runs a command and not a shell, a pane that loses the connection waits for <kbd>Enter</kbd> to make it again:

```toml
[[source]]
builtin = "ssh"
command = "ssh -t {1} 'tmux new -A -s main'"
```

A built-in source turned off:

```toml
[[source]]
builtin = "podman"
enabled = false
```

A sandbox's agent, in place of a shell beside it:

```toml
[[source]]
builtin = "sbx"
command = "sbx run --name {1}"
```

zsh in Docker containers, and a minute to list them:

```toml
[[source]]
builtin = "docker"
shells = "zsh bash"
list_timeout_seconds = 60
```

The workspace's variables in Kubernetes pods. This puts their values, secrets too, on a command line, where `ps` shows them in the pod and on this computer:

```toml
[[source]]
builtin = "kubernetes"
command = "kubectl exec -it -n {2} {1} -- env {env} sh"
env = '{name}="${name}"'
```
