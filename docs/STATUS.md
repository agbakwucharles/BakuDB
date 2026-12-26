# Status

Version 0.1.0, unreleased. Last checked on 25 December 2026.

"Verified" below means that it was run and the result was checked. Everything else is listed as not verified, even where the code exists.

## Implemented

| Area | What works |
| --- | --- |
| Connections | PostgreSQL, SQLite, MySQL, MariaDB, Redis, MongoDB. Groups, favorites, search, quick connect, test, URLs, sockets, TLS with client certificates, SSH tunnels by key, agent or password, timeouts, read-only profiles |
| Explorer | Databases, schemas, tables, views, routines, triggers, types, sequences, extensions, indexes, events, as far as each engine has them. Loads on demand, search, favorites |
| SQL editor | Tabs with their own session, completion from the real structure, formatting, parameters, running a selection, statement or script, cancelling, transactions, savepoints, isolation levels, history, saved queries |
| Results | Sorting, filtering, columns, copying, value and JSON inspection, export, clear marks on shortened results |
| Table data | Paging, sorting and filters on the server, row counts on request, foreign key navigation, editing with preview, conflict detection |
| Structure | Tables, columns, constraints, indexes, views, schemas, comments, with preview, warnings, and a dry run where the engine allows it |
| Diagrams | Automatic and saved layouts, search, filters, relationships drawn by hand, PNG export |
| Plans | PostgreSQL, MySQL and MariaDB as a tree, estimated or measured. SQLite steps |
| Administration | Sessions, locks, long transactions, sizes, slow queries, replication, metrics with optional history. PostgreSQL roles and privileges |
| Files | Import and export of CSV, JSON, SQL and Excel. Backup and restore with `pg_dump`, `mysqldump`, `mariadb-dump`, and online backup for SQLite |
| Comparison | Two databases of the same kind, with an ordered script that is never applied automatically |
| Code | Prisma, TypeScript, Python, SQLAlchemy, CREATE statements, queries, connection strings |
| Redis | Browsing with SCAN, all core types and streams, time to live, console, server information |
| MongoDB | Documents with BSON types, filters, aggregation, indexes, plans, commands |
| Interface | Dark, light and system themes, split view, resizable panels, command palette, configurable shortcuts |

## Verified

On macOS 27 with Apple silicon.

### Database versions

| Database | Tested with |
| --- | --- |
| PostgreSQL | 14.25, 18.7, 19.0 |
| MySQL | 8.4.8 |
| MariaDB | 13.1.2 |
| Redis | 8.12.2 |
| MongoDB | 8.0.16 |
| SQLite | The built-in version |

### Checks

- 86 Rust tests. Those for PostgreSQL ran against all three versions, and those for MySQL also against MariaDB.
- 43 interface tests.
- 20 end-to-end scenarios that drive the real interface against the real backend and databases, in Chromium and in WebKit, under the app's own content security policy. The MySQL scenario also ran against MariaDB, in Chromium.
- SSH tunnels against OpenSSH with keys, passphrases and an agent, and against a small test server for passwords and prompts.
- The packaged app starts from its disk image, restores its tabs, shows the editor, and stops cleanly when macOS asks it to.
- Storing, reading and deleting a password in the real Keychain.
- The Intel build starts under Rosetta, and the core tests pass as an Intel build.
- CI builds the code and runs the Rust tests on Linux, macOS and Windows. The tests with database servers and the end-to-end scenarios run on Linux.
- `yarn audit` finds nothing. `cargo audit` finds no vulnerability, and three unmaintained packages that only Linux uses.

### Speed

Optimized build on an Apple silicon Mac, with PostgreSQL 19 on the same computer and a table of 1,000,000 rows. A network adds its own time.

| Action | Time |
| --- | --- |
| Open the first page of the table | 10 ms |
| Open the page at row 900,000 | 270 ms |
| Run a query and keep 1,000 rows | 9 ms |
| Run a query and show 100,000 rows, until they are on screen | 230 ms |
| Export all rows to CSV (82 MB) | 0.6 s |

The backend used at most 166 MB of memory. Scrolling through 100,000 rows stayed at 60 frames per second in WebKit.

## Not verified

- **Linux and Windows.** Nobody has used the app window on either, and their installers have not been built.
- **Managed providers.** Supabase, Neon, Railway and Amazon RDS were not tested, only the way their URLs and poolers are recognized.
- **By hand in the packaged app:** system file dialogs, the menu, the question before quitting, and signing in to a database. The code behind them is covered by the tests above.
- **Other versions** of the databases, PostgreSQL replicas, Redis Cluster and Sentinel, and MongoDB replica sets.
- **The release workflow.** Written, but never run. The CI workflow runs on every push.

## Known limitations

- MySQL and MariaDB users can be viewed but not changed.
- The comparison leaves out functions, extensions, privileges and owners, and says so in its result.
- SQLite cannot change most things about an existing column. BakuDB explains this instead of rebuilding the table.
- Measured plans of statements that write are available for PostgreSQL only, and are always rolled back.
- MariaDB has no list of locks. Its slow queries need `performance_schema`, which is often off.
- Redis Cluster: only the keys of the connected node. Sentinel: connect to the server it watches instead.
- There is no backup, import or export of whole Redis or MongoDB databases.
- MongoDB with a checked host name does not work through an SSH tunnel, because the driver would compare the name with `127.0.0.1`. BakuDB says so and offers the alternatives.
- Queries are limited to 100,000 rows on screen. Exports are not limited.
- Monitoring runs while its tab is open. CPU, memory and disk of the server are not shown.
- The local database is not encrypted.
- Installers are not signed or notarized, and there is no automatic update.

## Remaining work

1. Run the app and the installers on Linux and Windows, and the Intel build on an Intel Mac.
2. Try the system features listed above by hand on each system.
3. Collect reports for managed providers and more database versions.
4. Sign and notarize releases.
5. Consider changing MySQL users, Redis Cluster, and importing hosts from BakuSSH.
