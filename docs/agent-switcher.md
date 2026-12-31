# Agent switcher and shared conversations

Design proposal. Open the [interactive prototype](agent-switcher.html)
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
  A busy agent accepts a queued message. Show it as queued until delivered.
  Keep failed submissions available to retry. Never redirect to Main.
- Opening a thread reads its transcript without starting inference or
  taking control from its parent. Background work continues. Surface
  approvals globally with the requesting agent, executor and action.

| Marker | Activity | Composer |
| --- | --- | --- |
| Green ● Running | Foreground work | Queue instructions |
| Dim ○ Idle | Awaiting instructions | Send instructions |
| Cyan ! Needs input | Pending user action | Open the specific request |
| ? Unknown | Unconfirmed or disconnected | Wait for live state |
| Dim – History | Recorded conversation only | Read only |

Keep status text visible without color. Show unread counts independently.
A failed or cancelled turn can leave a live agent idle. Show the outcome
in its transcript. Closing the switcher never cancels work.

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
Consume in order at the next safe model boundary after outstanding tool
responses. Wake an idle recipient. Sending never waits for a reply. A reply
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
   and recipientMessageId. Support `session_message_chunk` for streams.
   Cancellation targets a child only when its cancel capability is present.
3. Main uses ordinary `session/prompt`. ACP v1 disallows direct child
   prompts. Negotiate one optional Galaxy request on the attached root
   through the server capability `_meta["glxy/agentMessage"] = 1`.
   Advertise each writable child through its current capabilities'
   `_meta["glxy/agentMessage"] = 1`. Without support, retain read-only
   viewing and standard ACP cancellation where permitted.

Example proposed request and acknowledgement

```json
{"jsonrpc":"2.0","id":9,"method":"_glxy/agent/message","params":{"sessionId":"root","recipientSessionId":"child-3","clientMessageId":"u-17","content":[{"type":"text","text":"Check the release build too."}]}}
```

```json
{"jsonrpc":"2.0","id":9,"result":{"messageId":"m-42","status":"queued"}}
```

Authenticate the root attachment and recheck target membership and
writability at enqueue time. Deduplicate retries by root, authenticated
sender and clientMessageId. Reject reuse with different content or target.
Associate the delivered child user message with the acknowledgement via
namespaced metadata. No extra model turn on Main. Keep UI navigation,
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

## Production acceptance checks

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
