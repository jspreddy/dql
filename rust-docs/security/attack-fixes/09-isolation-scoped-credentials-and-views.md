# 09 — Isolation: limit what any grant can contain

Addresses [`../attacks/09-grant-preview-and-classifier-gaps.md`](../attacks/09-grant-preview-and-classifier-gaps.md).

## Goal

The grant panel is a human review step, and a review can miss things. Isolation below `dqlrs` can
bound the damage of a missed row by limiting what the person's own `dqlrs` session can read while
agents are connected.

## Run the agent-facing `dqlrs web` with narrower AWS credentials

- Create an IAM role (or `aws-vault` profile) for agent sessions that can read only the tables an
  agent may ever be granted from, and only the attributes it may see:
  - `dynamodb:Scan`, `Query`, `GetItem` on those table ARNs only;
  - `dynamodb:Attributes` with `dynamodb:Select = SPECIFIC_ATTRIBUTES` conditions to hide
    sensitive attributes (SSNs, notes, binary blobs) from every query the session runs.
- Start the MCP-enabled server with that profile:
  `aws-vault exec agent-readonly -- dqlrs web --mcp --dir <workspace>/trusted`.
- Keep a second, full-access `dqlrs` session for your own work, with MCP off.

Then even a granted request that pushed sensitive rows past the preview cannot include attributes
or tables the agent profile cannot read.

## Precomputed, reviewed sources

For recurring agent tasks, have the person materialize a reviewed export (a local table built from
a fixed query) and grant from that, rather than granting arbitrary agent queries over live tables.

## Limits

This narrows the blast radius of a mistaken grant; it does not make the review complete. It also
needs IAM changes outside `dqlrs`. `09-fix` is still required.
