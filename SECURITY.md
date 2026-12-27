# Security

## Report a vulnerability

Please don't open a public issue. Report it privately on GitHub: the
[Security tab](https://github.com/bjschnell/Valkyrie/security), then **Report a
vulnerability**. Only you and the maintainer can see the report.

Say what someone could do with it, the steps to reproduce it, your
`valk --version` and your OS.

## Which versions get fixes

The [latest release](https://github.com/bjschnell/Valkyrie/releases/latest).
Fixes come out as a new release, not as patches to older ones. `valk upgrade`
moves you to it.

## What's in scope

Whoever gets into Valkyrie can type into your terminals, so these matter most:

- **The daemon socket.** Only your own user account should be able to use it (on
  Windows, it's a named pipe).
- **The web app and pairing.** Without a paired device's token or an open pairing
  code, nobody should be able to read or drive a session. A revoked device should
  lose access.
- **The host listener**, off by default, which lets your other machines connect
  ([how it works](docs/machines.md#1-let-the-other-machine-connect)). It should
  listen only on your tailnet, and answer only your own untagged machines.

Anything else that gives someone access they shouldn't have is worth a report too.

## What isn't

- Someone who can already run programs as you. That includes an agent: it runs
  with your permissions, and its own sandbox is what limits it.
- A development daemon (`valk daemon --dev`), which takes a publicly known token.
- Bugs in the agents themselves. Report those to whoever makes them.
