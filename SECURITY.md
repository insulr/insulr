# Security policy

## Report a vulnerability

Report it privately with [GitHub's form](../../security/advisories/new), which is also behind Report a vulnerability on the repository's Security tab. Please don't open a public issue for it.

Say what an attacker controls and what they get from it, how to reproduce it, and what `insulr debug info` prints. That output names no workspace, file, or secret.

## Versions that get fixes

Fixes go into the next release. Earlier releases don't get them.

## What counts as a vulnerability

The [threat model](docs/development/threat-model.md) says what Insulr trusts, and lists the gaps already known. A way across one of these boundaries that it doesn't describe is a vulnerability:

- another user of the same computer reaching your terminals, secrets, or files through Insulr
- what a terminal prints doing more than the threat model says it can
- a web page, or a document in a viewer, getting out of WebKit's web process or reaching Insulr
- another machine, over a connection or a link, running something on this computer or reading from it
- a program in a sandbox getting more from an application pane's compositor than a sandboxed program should

A program that runs as you, including an AI agent in a pane, already has your access. It can read your terminals and secrets without Insulr, so that isn't a vulnerability in Insulr. Workspaces and profiles sort your work and don't confine what runs in them.
