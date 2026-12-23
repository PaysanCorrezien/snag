# snag

A central log of the environment problems coding agents hit across a fleet: disk full,
missing tools, broken setup, missing data. Agents keep working around them; `snag`
makes sure each one is reported once, counted when it repeats, and visible in one place.
Agents also record project improvements they come across, in a separate list you judge.

One binary is both the client and the server.

```sh
snag report "uv not on PATH in Codex shells" -k tool -d "uv: command not found" -w "used pip"
snag log                    # recent reports: when, which device, agent, thread
snag log --host gpu         # only reports from gpu
snag ls                     # open issues, most recent first, with count and hosts
snag ls --all --host gpu    # include resolved; only issues seen on gpu
snag show 12                # every occurrence: host, agent, thread, repo, detail, workaround
snag resolve 12 -m "added uv to base profile"

snag suggest "Cache the persona seed between runs" -d "saves 40s per run; scripts/seed.ts"
snag ls --suggestions --repo app    # ideas waiting for a decision, for one repository
snag accept 31                      # worth doing; nothing starts by itself
snag decline 32 -m "rewrite planned"

snag serve --listen 100.x.y.z:8377 --db /var/lib/snag/snag.db   # the server
```

- **Never blocks the agent.** `report` always exits 0. If the server is unreachable the
  report goes to `spool.jsonl` in the config directory and is sent by the next `snag` call.
- **Dedupe.** Same kind and normalized title is the same open issue. A conservative word-overlap
  match also groups uniquely matching reworded titles; ambiguous matches remain separate. A report after an issue was resolved opens a new one.
- **Suggestions** are entries of kind `suggestion`. `snag ls` and `snag log` show only problems. An idea
  merges only with the same idea in the same repository. Repeating a judged idea raises its count and
  keeps the decision; after `snag resolve` marks it done, a repeat opens a new one.
- **Context added automatically:** short hostname, agent (`AI_AGENT`, Claude Code, Codex),
  thread (`T3CODE_THREAD_ID`, `CLAUDE_CODE_SESSION_ID`, `CODEX_THREAD_ID`), cwd and git origin.
  Override with `SNAG_HOST`, `SNAG_AGENT`, `SNAG_THREAD`.
- **Secrets.** Obvious tokens (`token=`, `Bearer`, `ghp_`, `sk-`, `AKIA`…) are masked before
  sending. It is best effort; the skill tells agents not to include secrets.

## Setup

Server (one host, plain HTTP: bind it to a Tailscale or other private address only):

```sh
SNAG_TOKEN_FILE=/run/secrets/snag-token snag serve --listen 100.x.y.z:8377 --db /var/lib/snag/snag.db
```

Each client host, once:

```sh
snag login http://100.x.y.z:8377 --token <token>
```

Settings resolve as flags (`--url --token`), then `SNAG_URL` / `SNAG_TOKEN` (each also as
`*_FILE`), then `config.json` (mode 0600) in `~/.config/snag`, `~/Library/Application Support/snag`
or `%APPDATA%\snag`.

Install the two agent skills, [`snag`](skill/SKILL.md) for problems and
[`snag-suggest`](skill/snag-suggest/SKILL.md) for improvements, into `~/.agents/skills/<name>/`
and `~/.claude/skills/<name>/`.

Open the server address in a browser for a read-only list, most recent first, with search
and a tab each for problems and suggestions. Agents get the same with `snag ls <query>`. The viewer needs no token: bind the server
only to a trusted private network. It shows the latest 200 matching issues.

## API

Bearer token on the existing API except `GET /health`. The viewer and its `/ui/` endpoints do not require a token. `POST /report`, `GET /issues?status=open|acknowledged|accepted|declined|resolved|all&suggestions=1&repo=&host=&q=`,
`GET /log?host=&limit=`, `GET /issues/<id>`, `POST /issues/<id>/ack|accept|decline|resolve {"note"}`. SQLite storage.

## License

MIT
