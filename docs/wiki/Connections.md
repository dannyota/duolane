# Connections

| Mode      | Use it for                                                       | Start Claude Code                                  |
| --------- | ---------------------------------------------------------------- | -------------------------------------------------- |
| Intercept | Local Claude Code with Remote Control and the Codex model picker | `duolane claude`                                   |
| Gateway   | Clients that support a custom Anthropic base URL                 | `ANTHROPIC_BASE_URL=http://127.0.0.1:18765 claude` |

## Intercept

```bash
duolane serve --intercept
```

In another terminal, launch `duolane claude` with any Claude Code flags you
need. Add `--remote-control` to open Remote Control at startup. The launcher
sets up a local HTTPS proxy and process-scoped trust. duolane intercepts only
`api.anthropic.com` and tunnels other hosts. It does not install a system CA.
The wrapper removes `ANTHROPIC_BASE_URL` from the launch and refuses to start
when a proxy variable already names another proxy.

To start the listener without the flag, set `DUOLANE_INTERCEPT=true` or
`"intercept": true` in `config.json`. It listens on `127.0.0.1:18766`;
`DUOLANE_INTERCEPT_PORT` or `interceptPort` changes the port.

For Claude Code background agents and other sessions the wrapper cannot reach,
opt in to persistent user settings:

```bash
duolane intercept setup
```

Setup edits the Claude Code user settings file. It stores the proxy password
there, readable only by you, and adds the Codex `modelPicker` list when you have
none. Restart running Claude Code sessions afterward. The proxy must stay
running for those sessions.

To restore the previous setup, run `duolane intercept cleanup`. It removes each
setting that still holds the value setup wrote, deletes the intercept files, and
reminds you to restart Claude Code.

The certificate lasts 90 days. `duolane serve` and `duolane claude` warn when
fewer than 14 days remain, and `duolane claude` refuses to launch once it has
expired. To replace it, stop the proxy, run `duolane intercept renew`, then
restart the proxy and Claude Code.

## Gateway

Start `duolane serve`, then run this in another terminal, with your port if you
changed `PORT`:

```bash
ANTHROPIC_BASE_URL=http://127.0.0.1:18765 claude --model sol
```

For a persistent gateway URL, merge this into your Claude Code user settings.
The optional `modelPicker` entries make the Codex aliases selectable:

```json
{
  "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:18765" },
  "modelPicker": {
    "options": [
      { "model": "terra", "label": "Terra (Codex)" },
      { "model": "sol", "label": "Sol (Codex)" },
      { "model": "astra", "label": "Astra (Codex)" },
      { "model": "luna", "label": "Luna (Codex)" }
    ]
  }
}
```

To use your Claude subscription, leave `ANTHROPIC_API_KEY` and
`ANTHROPIC_AUTH_TOKEN` unset. Claude Code disables Remote Control when
`ANTHROPIC_BASE_URL` points at a gateway.

The gateway speaks plain HTTP. Keep it bound to loopback; use an encrypted path
such as an SSH tunnel when you need to reach it from another machine. See
[Configuration](Configuration.md) for the required proxy token when binding
beyond loopback.
