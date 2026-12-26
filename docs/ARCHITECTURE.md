# Architecture

BakuDB has three layers. Each only knows the one below it.

```
src/                 React interface. Shows state and calls commands.
   │  Tauri IPC: 93 commands, each allowed by name
src-tauri/           The app: commands, local storage, credentials, dialogs, logs
   │  Rust calls
crates/core/         Databases: adapters, SQL, editing, files, tunnels. No interface code.
```

## The core

| Module | Job |
| --- | --- |
| `adapter` | The `Session` and `Adapter` traits of the SQL engines. See [ADAPTERS.md](ADAPTERS.md). |
| `pg`, `mysql`, `sqlite` | The SQL adapters |
| `redis_db`, `mongo` | Workspaces of their own. A relational interface would misrepresent these databases. |
| `manager` | Open connections, the browsing pool, and the session of each editor tab |
| `sql` | Lexer, statement splitting, classification, warnings, parameters, quoting |
| `data` | Browsing, filtering and editing of table rows |
| `ddl` | Structure changes: the statements, what they risk, and running them |
| `compare` | Differences between two databases as an ordered script |
| `codegen` | Prisma, TypeScript, Python, SQLAlchemy, SQL |
| `import`, `export`, `script`, `backup` | Files |
| `ssh`, `tls`, `config` | Tunnels, certificates, profiles and URLs |
| `error`, `job` | One error type with a kind, and long work with progress and cancellation |

### Connections

- Browsing uses a pool of at most `max_connections` sessions, 5 by default.
- **Every editor tab has a session of its own.** Transactions, session settings and temporary tables therefore belong to one tab. The number of tab sessions has the same limit.
- A session that is given up in the middle of a transaction is closed, never returned to the pool.
- A session that was idle for a while is checked before it is used again. If a connection breaks while a statement runs, the error says that the outcome is unknown. Nothing is repeated.
- Statements are cancelled through a separate connection to the server, as each protocol intends.

### SQL text

`sql::split` finds the end of a statement with a lexer that knows strings, comments, dollar quotes, `BEGIN … END` bodies and `DELIMITER`. It never looks for semicolons alone. The class it assigns (read, write, structure, session, transaction) drives warnings, and decides which statements may be measured or exported. It is a help for the user and not a security boundary. Read-only profiles rely on the server session instead.

### Values

Values travel as text exactly as the server wrote them, or as bytes. That way numbers keep every digit. Long values are shortened for the interface and loaded in full on request.

### Editing rows

The interface sends changes: the key of the row, the new values, and the values that were on screen. `data::apply` turns them into statements with bound parameters in one transaction, or in a savepoint if one is open. Each must match exactly one row. Otherwise everything is undone and reported as a conflict. A table without a primary key or a unique key without NULLs cannot be edited. The preview uses the same builder, with literals in place of parameters.

### Structure changes and migrations

`ddl::plan` returns statements together with warnings about data loss, locks and implicit commits. PostgreSQL and SQLite run them in a transaction, and can try them out and roll back. MySQL and MariaDB commit each one, and the interface says so. `compare` produces the same kind of plan and only ever exports it or opens it in an editor.

### Large data

Queries stop at the row limit, and results at a limit in bytes. Exports and imports stream through a bounded channel, so a slow disk slows the query instead of filling memory. PostgreSQL uses `COPY`.

## The app layer

- **Commands** in `src-tauri/src/commands` are thin. They check arguments and call the core. `command_list.rs` creates one permission per command. A test makes sure that the list, the handler, the permissions and the interface agree.
- **Local storage** is SQLite with migrations in `src-tauri/migrations`. It holds profiles, groups, favorites, saved queries, history, diagram layouts, the backup list, optional monitoring samples, settings and window state. Limits for history and samples are applied at start and when settings change. Query results are never stored.
- **Credentials** go through the `SecretStore` trait to the system's credential store. SQLite only records whether one exists.
- **Files.** `file_pick` opens a system dialog and remembers the chosen path. Commands refuse every other path.
- **Closing.** The window asks about open transactions and unsaved changes. Then sessions are rolled back and closed, and tunnels end.

## The interface

- `store.ts` holds connections, tabs, layout and settings with Zustand.
- `tabs/` has one component per kind of tab. `sidebar/`, `dialogs/` and `components/` hold the rest.
- `lib/meta.ts` caches database structure for the explorer, completion and diagrams. It is cleared on refresh and after structure changes.
- `lib/pending.ts` holds changes that were made in a grid but not written yet.
- The grid renders only visible rows and columns.
- Capabilities reported by the adapter decide which actions appear. The engine's name only decides wording and syntax, such as type names and shortcuts for SQL.

## Working with BakuSSH

Tunnels are built in and need no other app. `SshConfig` has the same fields as a BakuSSH host: host, port, user, method and key file. A later version could import hosts from there. Nothing of that kind exists yet.
