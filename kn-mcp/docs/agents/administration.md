# Security administration

You may read much of the tenant's security administration as your person, and draft changes to
it. You never change it yourself: your person approves each change at their own terminal.

All of it is on the server "Kelta MCP: workspace setup", the address that ends in `/admin`. The
everyday server names no configuration or log collection and has no draft tool.

## What you may read

The `admin` toolset reads search indexes and reindexes, admin settings and setting values,
credentials and their tests (never a secret), tenant modules, their applies, versions and dead
letters, sandboxes, the email log, connected-app grants and an invitation's delivery work, and
your own operation plans. `list_records`, `get_record` and `describe_collection` also name the
system collections you may read (`list_collections` with `includeSystem` marks each `agentRead`):
users and profiles and their grants, the audit trail, connected apps, sandboxes, egress hosts,
credentials and other setup.

The `admin` toolset also reads the tenant's **request log, logs and metrics** (`list_requests`,
`get_request`, `list_logs`, the metric reads), for a person who holds `KN_OBSERVABILITY__READ`.

Some of these reads come from **read-only grants**: `MANAGE_USERS`, `MANAGE_CONNECTED_APPS` and
`MANAGE_SANDBOXES`. This server may use them to read what they show, for a person who holds them,
and can never use them to change anything: a write that needs one is refused, whatever your person
holds. Every read is decided as your person: what they cannot see, you cannot see.

## Drafting a change

A change to security administration is a **plan-tier operation**. You never call it; you draft it.
Each one has a draft tool, `draft_<operation>` (`draft_request_user_invitation`,
`draft_revoke_connected_app_grant`, `draft_start_search_reindex`, `draft_refresh_sandbox`, ...).
Its arguments are the operation's, plus `note`: your explanation, shown to your person as your
words.

**A draft changes nothing.** It stores an operation plan: the operation, its parameters, its body
and the digest of that exact request. Its result is the plan, with `approval.command`, for example
`kelta approve 0193…`. Then:

1. Show your person what the plan does and the command, and ask them to run it at their own
   terminal. They see the request, the records it names and your note, and type a confirmation.
2. Read the plan's state with `get_operation_plan`: `pending` until they act, then `applied`,
   `failed` (with its error codes) or `unknown`; `withdrawn` or `expired` if it was not carried
   out. `withdraw_operation_plan` withdraws a pending plan you drafted.

A direct call that needs an approval is refused `403 OPERATION_NEEDS_APPROVAL`. The error names the
draft tool to use; on the everyday server it names the operation and this server's address. An
apply that carries out a plan you made (a module plan from `plan_tenant_module`, a config plan from
`plan_config`) is drafted with that plan's `planDigest`: your person's terminal recomputes the plan
and refuses one that changed. A sandbox refresh is planned by your person at approval.

## No secret comes back

No plan-tier operation answers a secret, a token, a password or a sign-in link: those stay with
people. Credentials are read without their secret, and a claim link is never drafted: draft an
invitation, which mails the link to the user.

## What a plan does not protect

A plan protects your person only while you act through this server's delegated token. If you run
on your person's own machine with their own CLI profile (for example through `kelta mcp serve`)
and can run commands there, you are acting as your person: nothing stops you from running their
CLI directly, so a plan protects nothing in that setup. Never run `kelta approve` yourself, and
never ask your person to approve a plan they have not read.
