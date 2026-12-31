# Agent switcher and shared conversations

The session server implements native teams for ACP clients that advertise
`subagents`. The TUI switcher remains a design proposal.
Open the [interactive prototype](agent-switcher.html)
locally in a browser. It simulates seven agents, stores demo messages in
browser storage and sends nothing over the network. Reset demo clears it.

## One composer, one explicit recipient

Open `/agent` or `/subagents` in any conversation. Keep the transcript
visible above the list. Pin Main first, then show agents in creation order
with the task and parent for nested work. Keep selection stable by ID as
statuses change. Give agents with identical names distinct short labels.
Scroll the list to keep the highlighted row visible.

- ↑ and ↓ move the highlight. Enter opens the conversation. Esc dismisses
  the list without changing the recipient. Alt+← and Alt+→ cycle directly.
- Show the recipient beside the input even when the list is closed. Store
  drafts, scroll position and unread markers independently per conversation.
  Bind a submission to its recipient before asynchronous work begins.
- Enter sends directly to the selected agent. An idle agent starts a turn.
  For a busy agent, offer Queue and Steer with Queue selected initially.
  Keep failed submissions available to retry. Never redirect to Main.
- Opening a thread reads its transcript without starting inference or
  taking control from its parent. Background work continues. Surface
  approvals globally with the requesting agent, executor and action.

| Marker | Activity | Composer |
| --- | --- | --- |
| Green ● Running | Foreground work | Queue or steer |
| Dim ○ Idle | Awaiting instructions | Send instructions |
| Cyan ! Needs input | Pending user action | Open the specific request |
| ? Unknown | Unconfirmed or disconnected | Wait for live state |
| Dim – History | Recorded conversation only | Read only |

Keep status text visible without color. Show unread counts independently.
A failed or cancelled turn can leave a live agent idle. Show the outcome
in its transcript. Closing the switcher never cancels work.

## Native team tools

- `spawn_agent(title, instructions)` creates an independent conversation
  and returns its ID. It inherits the caller's provider, model and working
  directory. Children can also delegate.
- `list_peers()` returns the caller ID and the root's live agents, including
  parent IDs, titles and running flags. The executor tool `list_agents`
  discovers agent definitions on disk.
- `send_message(recipient, message, mode="queue")` addresses any other live
  member. A reply is a separate call. Include the intended reply recipient
  when delegating.

All three use the usual model tool settings. Native children share the
root's live executor routes, working directories, jobs and dynamic MCPs.
They cannot attach or disconnect them through the management tools.
Approvals carry the requesting session ID. The server chooses an
`AgentBackend` per member. A future external ACP process would connect
to this broker. Client code never has to launch it or proxy its traffic.

### Delivery modes

Both the user request and the agent tool accept `mode`.

| Mode | Busy recipient | Idle recipient |
| --- | --- | --- |
| `queue` (default) | Wait for the active turn to finish | Start a turn |
| `steer` | Insert before the next inference in this turn, after tool results | Start a turn |

If a turn ends without another inference, outstanding steering messages
remain in the inbox for the next turn. Steering can pass older queued
work. It never interrupts a running tool or bypasses permission prompts.
Use `session/cancel` for explicit interruption when advertised.

Limit each root to 32 children, each inbox to 32 pending messages and
each message to 64 KiB of text. The broker allows 64 autonomous spawn
or send attempts per attachment or user input. A user message contains
one text block. Use a unique clientMessageId of at most 256 bytes.

## Session server owns the team

Give every agent a durable public session ID, root ID, immediate parent ID
and creation order. Keep the ownership tree separate from communication.
Any member can address any other reachable member of that root, including
siblings, descendants and Main. Main need not relay messages or spend
tokens on private exchanges.

Expose model tools to enumerate reachable peers and send a message by ID.
Return task, parent, availability and stable ID in discovery. Derive sender
identity from the calling agent. Reject cross-root delivery even with a
valid target ID. Treat peer text as attributed agent input. A message
grants no executor, MCP or approval rights. Apply the recipient’s current
permissions. A peer can never answer a user approval.

Use a durable inbox per recipient and one turn at a time per agent. Commit
the sender and recipient records and inbox entry together before acknowledging.
Consume in arrival order within each delivery mode. Wake an idle recipient.
Sending never waits for a reply. A reply
is an explicit new message. Delivery receipts do not trigger inference.
Bound queue depth and autonomous exchanges per root and expose exhaustion
to the sender. Keep direct user input available to break a loop.

## ACP contract for any frontend

Use [ACP v1 subagents](https://agentclientprotocol.com/protocol/v1/subagents)
and [session-directed messages](https://agentclientprotocol.com/protocol/v1/prompt-turn#session-directed-messages).

1. The client advertises `subagents`. On the immediate parent, emit
   `session/update` with `subagent_update` before any child traffic.
   Apply title, description, state and capabilities as patches. An omitted
   field retains its value and null clears it. Use the activity state for
   the dot. An open session alone says nothing about running work.
2. Route transcript updates and permission requests by their original
   session IDs even when hidden. Mirror peer delivery with `session_message`
   in both transcripts. Link their local message IDs using senderMessageId
   and recipientMessageId. Galaxy sends complete text blocks.
   Cancellation targets a child only when its cancel capability is present.
3. Main uses ordinary `session/prompt`. ACP v1 disallows direct child
   prompts. Negotiate one optional Galaxy request on the attached root
   through the server capability `_meta["glxy/agentMessage"] = 1`.
   Advertise each writable child through its current capabilities'
   `_meta["glxy/agentMessage"] = 1`. Without support, retain read-only
   viewing and standard ACP cancellation where permitted.

Example request and acknowledgement

```json
{"jsonrpc":"2.0","id":9,"method":"_glxy/agent/message","params":{"sessionId":"root","recipientSessionId":"child-3","clientMessageId":"u-17","mode":"steer","content":[{"type":"text","text":"Check the release build too."}]}}
```

```json
{"jsonrpc":"2.0","id":9,"result":{"messageId":"m-42","status":"queued"}}
```

Authenticate the root attachment and recheck target membership and
writability at enqueue time. User message IDs are scoped to the root.
Deduplicate retries by root, sender and clientMessageId. Reject reuse with different content or target.
Match the child user message to its acknowledgement by messageId. The
transcript event confirms acceptance into the inbox, and may arrive before
the response. No extra model turn on Main. Keep UI navigation,
keybindings and unread badges local to each client.

## Resume the entire team

Galaxy's Resume action uses **session/load on the root** for a fresh UI.
ACP session/resume skips history and is suitable only when the client
already has a complete transcript. Never load or resume a child separately.

- Persist every agent's ordered conversation events, tool calls and
  results, user input, peer messages, ownership, model configuration and
  inbox delivery positions. Keep the visible history across compaction.
  Include idle, failed, archived, nested and never-viewed agents.
- Replay a consistent snapshot with ancestors announced first. Keep each
  child's original ID and event order. Buffer live changes across the
  snapshot boundary. Replaying a tool call, message or permission request
  must never execute it again. Report missing history explicitly.
- Clear stale child activity and mutation permissions on reconnect. During
  load, historical states confer no rights. Publish fresh state and
  capabilities after the response. Restore live conversations with their
  own context. Keep unavailable runtimes visible as history. Never infer
  a successful turn or rerun an interrupted command from the log.
- Reconcile pending inbox entries with committed deliveries before waking
  recipients. Preserve each client's chosen thread if still available.
  Restoring transcripts does not restore OS processes or Monty workers.

The server stores mailbox entries and both transcript views in one SQLite
transaction. It claims each delivery before running inference. A crash
after claim can interrupt processing. The message remains visible in
history and is never rerun automatically. Send a new instruction to retry.

## Verification

Run `cargo test -p glxy-acp --test all team_test` in `glxy/` to exercise
the ACP broker against mock inference. Storage tests run with
`cargo test -p glxy --lib session::team`.

### Additional acceptance checks

Run a real server with mock inference, two siblings and a grandchild.
Send a user instruction to one sibling and a peer message from the other
while Main is busy. Verify attribution, queue order and permission routing.
Exercise duplicate retries and cross-root rejection. Disconnect during
a tool call. Restart the server and load Main from a fresh client. Compare
the entire ordered transcript of **every** session before and after,
including the unopened grandchild. Verify no side effects repeat and
continue a restored idle child's conversation using its previous context.
Repeat with a standard client without Galaxy extensions and with a client
without subagent support.
