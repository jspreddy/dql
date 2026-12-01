# 07 — Isolation: agent-written text never reaches the runner unreviewed

Addresses [`../attacks/07-statement-splitter-smuggling.md`](../attacks/07-statement-splitter-smuggling.md).

## Goal

Statement smuggling is a parser bug inside `dqlrs`, so no process boundary removes it. What
isolation can do is keep agent-written text out of the files the person runs without a review
step, so a smuggled line has to pass a human diff first.

## Layout

Reuse the staged folder from [`06-isolation`](06-isolation-staged-agent-query-folder.md):

```text
<workspace>/
  trusted/        # person-owned, files 0444; the only folder the person runs
  agent-drafts/   # the only folder the agent (MCP or sandboxed shell) can write
```

- Run the MCP server for the agent with `--dir <workspace>/agent-drafts`, or bind-mount only
  `agent-drafts` read-write in the agent's sandbox.
- Promote a draft into `trusted/` by copying it after reading a diff that shows every byte. A
  plain `git diff` shows `'\\'` literally; a rendered editor view may not draw attention to it.

## Promotion check

Make promotion a script that refuses files the parser and splitter disagree on, until `07-fix`
makes that impossible:

```bash
# promote.sh FILE — refuse when the line count of statements looks smuggled
grep -q "\\\\\\\\'" "$1" && { echo "escaped backslash before quote: review by hand"; exit 1; }
cp "$1" ../trusted/ && chmod 0444 "../trusted/$(basename "$1")"
```

## Limits

This narrows who can introduce the line; it does not stop the bug. A person who runs a draft
directly from `agent-drafts/` is exposed again.
