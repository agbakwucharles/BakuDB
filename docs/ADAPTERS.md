# Adding a database

First decide what kind of database it is. If it has SQL, tables and transactions, implement the traits below. If not, give it a workspace of its own, as `redis_db.rs` and `mongo.rs` do. Do not stretch the SQL traits to fit.

## An SQL engine

1. **Engine.** Add it to `Engine` in `model.rs`, with its label and default port. The compiler then points to most places that need a decision.
2. **Session.** Implement `Session` from `adapter.rs`, one struct per physical connection:

   | Method | Expectations |
   | --- | --- |
   | `run` | One statement of the user, exactly as written. Keep at most `limit` rows, set `truncated` if there were more, and return notices. |
   | `fetch`, `exec` | Generated statements. Values are always bound. |
   | `stream` | All rows through the channel. Stop quietly when the receiver is gone. |
   | `canceller` | Works while the session is busy, usually through a second connection. |
   | `tx_state` | What the server says, not what was sent. Structure changes may have committed. |
   | `is_closed` | Cheap, without a round trip. |

3. **Adapter.** Implement `Adapter`. `connect` checks TLS as the profile asks and applies the timeouts and read-only mode. `info` reports `Capabilities`. Only claim what this server and this user can do, because the interface shows exactly that. Leave optional methods out if there is nothing real to return.
4. **SQL dialect.** Teach the lexer in `sql/` its quotes, comments and statement bodies, and `dialect.rs` its quoting. Then extend `ddl.rs` for its syntax. Return `Error::unsupported` with a hint for what it cannot do.
5. **Registration.** Return the adapter from `for_engine`.
6. **Interface.** Add label and port to `ENGINES` in `src/lib/format.ts`, and what is specific to the connection dialog to `ProfileDialog.tsx`.

## Rules

- **Errors.** Map driver errors to `Kind`. The interface reacts to `NeedsSecret`, `Auth`, `Tls`, `Network`, `Cancelled`, `ReadOnly`, `Conflict` and `ConnectionLost`. Keep the server's own message, code and position.
- **Values.** Return them as the server writes them. Never round numbers through a float.
- **Unknown is not zero.** Use `Metric::missing` with the reason if a number is not available.
- **Row identity.** Fill `row_key` only with a key that is unique and cannot be NULL.
- **Never retry** a statement whose outcome is unknown.
- **Never log** statements, parameters or addresses with credentials.

## Tests

Add `crates/core/tests/<engine>.rs`. The helpers in `tests/common` start a throwaway server from a folder named by an environment variable. At least cover:

- logins, wrong passwords, and every TLS mode, with a wrong certificate and a wrong host name
- names and values that need quoting: quotes, backslashes, emoji, reserved words
- exact values: large decimals, dates, binary, NULL and empty text
- introspection, and that generated structure recreates the same table
- cancelling, limits, timeouts, a lost connection, and read-only mode
- edits that conflict, and edits that fail halfway

MariaDB shows why real servers matter. Its adapter was written from the documentation, and the first run against a server found a view that could never have worked.
