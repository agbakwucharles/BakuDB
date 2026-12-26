<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="112" alt="BakuDB logo"></p>

<h1 align="center">BakuDB</h1>

<p align="center">A lightweight, open-source database development studio featuring SQL editing, data exploration, schema management, and performance analysis.<br>Part of <strong>Baku Tools</strong> by <a href="https://www.techwithbaku.app/">TechWithBaku</a>.</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/agbakwucharles/BakuDB" alt="License: MIT"></a>
  <a href="https://github.com/agbakwucharles/BakuDB/actions/workflows/ci.yml"><img src="https://github.com/agbakwucharles/BakuDB/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <a href="https://github.com/agbakwucharles/BakuDB/releases"><img src="https://img.shields.io/github/v/release/agbakwucharles/BakuDB?include_prereleases&label=release" alt="Latest release"></a>
  <a href="#supported-systems"><img src="https://img.shields.io/badge/tested%20on-macOS-informational" alt="Tested platform: macOS"></a>
</p>

![BakuDB with a SQL query on a demo shop database and its result](docs/screenshots/sql-editor.png)


BakuDB is a desktop app for working with databases: browse and edit data, write SQL, change structures, compare and back up databases, and see what a server is doing. It supports PostgreSQL, SQLite, MySQL, MariaDB, Redis and MongoDB, on macOS, Linux and Windows.

Everything stays on your computer. There is no account, no cloud service, no telemetry and no subscription. BakuDB is open source under the [MIT license](LICENSE), by TechWithBaku, as part of Baku Tools.

> **Status: 0.1, first release.** It has been run and tested on macOS (Apple silicon) with PostgreSQL 14, 18 and 19, MySQL 8.4, MariaDB 13.1, SQLite, Redis 8 and MongoDB 8. On Linux and Windows, CI builds the code and runs the tests, but nobody has tried the app by hand. [docs/STATUS.md](docs/STATUS.md) lists exactly what has been verified.

## What it does

| | PostgreSQL | MySQL, MariaDB | SQLite | Redis | MongoDB |
| --- | --- | --- | --- | --- | --- |
| Browse objects and data | ✓ | ✓ | ✓ | Keys | Collections |
| Edit data with preview | ✓ | ✓ | ✓ | ✓ | ✓ |
| SQL editor with completion | ✓ | ✓ | ✓ | Console | Queries, pipelines, commands |
| Change structures with preview | ✓ | ✓ | What SQLite allows | – | Indexes, collections |
| Execution plans | Estimated and measured | Estimated, measured for reads | Steps only | – | ✓ |
| Diagrams, comparison, code | ✓ | ✓ | ✓ | – | – |
| Import and export | ✓ | ✓ | ✓ | – | – |
| Backup and restore | `pg_dump` | `mysqldump`, `mariadb-dump` | Built in | – | – |
| Monitoring | ✓ | ✓ | File facts | ✓ | ✓ |
| Users and roles | View and change | View | – | – | – |

- **Connections.** Groups, favorites, database URLs, Unix sockets, TLS with client certificates, SSH tunnels, timeouts and read-only profiles. Accepts the URLs of managed PostgreSQL such as Supabase, Neon, Railway and Amazon RDS, and points out poolers and reserved commands. No provider has been tested yet.
- **SQL editor.** Every tab has its own connection and transaction, so nothing leaks between tabs. Runs a selection, a statement or a script, and can be cancelled.
- **Safe editing.** Changes are collected, shown as SQL, and written in one transaction. If someone else changed a row in the meantime, nothing is overwritten.
- **Migrations you review.** A comparison produces a script with warnings and a dry run where the database allows one. BakuDB never applies it by itself.

## Screenshots

The real interface and backend, connected to a throwaway PostgreSQL 18 server with made-up data. For these pictures the interface ran in a browser through a development bridge, so they have no window frame.

**Table data with typed columns**

![Table data with typed columns](docs/screenshots/table-data.png)

**Diagram of tables and their foreign keys**

![Diagram of tables and their foreign keys](docs/screenshots/schema-diagram.png)

**Measured execution plan with the share of time of each step**

![Measured execution plan with the share of time of each step](docs/screenshots/execution-plan.png)

**Live figures of a PostgreSQL server**

![Live figures of a PostgreSQL server](docs/screenshots/monitoring.png)

## Supported systems

| System | State |
| --- | --- |
| macOS, Apple silicon | Run and tested |
| Linux, x86-64 | Set up in CI, [not yet tested as an app](docs/STATUS.md) |
| Windows 10 and 11, x86-64 | Set up in CI, [not yet tested](docs/STATUS.md) |

## Technology

| Part | Built with |
| --- | --- |
| Desktop shell | Tauri 2 |
| Backend | Rust, Tokio, rustls, SQLite, and native database drivers |
| Interface | React 19, TypeScript, Tailwind CSS, Radix UI, Monaco Editor, TanStack Table, React Flow, Recharts |
| Build and tests | Vite, Vitest, Playwright, Cargo, Yarn 1 |

## Install

There are no published downloads yet. Build it from source as described below. [docs/INSTALLATION.md](docs/INSTALLATION.md) covers installers and system requirements.

## Build from source

You need [Rust](https://rustup.rs) 1.95 or later, Node.js 22 or later, Yarn 1, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system. Windows also needs [NASM](https://www.nasm.us).

```sh
yarn install
yarn tauri dev      # run in development
yarn tauri build    # build an installer for this system
```

To run the checks:

```sh
yarn lint && yarn test && yarn build
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Privacy and safety

- BakuDB contacts only the databases and SSH servers you enter. It does not check for updates.
- Passwords are kept in Keychain, Windows Credential Manager or Secret Service. They never appear in BakuDB's files, logs, or the arguments of the tools it starts.
- Query results are not stored. The text of your queries is kept in a local history, which you can limit or turn off. A private tab is never recorded.
- TLS certificates are checked by default, and tunnels listen on this computer only.
- Warnings about dangerous SQL are a help, not a guarantee. To be sure that nothing is changed, connect with a database user that may only read.

## Known limits

- **Redis Cluster and Sentinel.** BakuDB shows the keys of the one node it is connected to.
- **MySQL and MariaDB users** can be viewed but not changed.
- **Schema comparison** leaves out functions, privileges and owners.
- **Backups of PostgreSQL and MySQL** need the database's own tools on this computer.
- **Monitoring** shows what the database reports. CPU, memory and disk of the server are not available this way.

[docs/STATUS.md](docs/STATUS.md#known-limitations) has the full list.

## Architecture

`crates/core` holds the database adapters, SQL, editing, files and tunnels. `src-tauri` is the app: commands, local storage, credentials and dialogs. The React interface shows state and calls allow-listed commands. [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) describes the layers, and [docs/ADAPTERS.md](docs/ADAPTERS.md) explains how to add a database.

## Roadmap

- Run the app and its installers on Linux and Windows
- Collect reports for managed providers and more database versions
- Sign and notarize releases
- Consider changing MySQL users, Redis Cluster, and importing hosts from BakuSSH

## Documentation

[Installation](docs/INSTALLATION.md) · [Architecture](docs/ARCHITECTURE.md) · [Adding a database](docs/ADAPTERS.md) · [Development](docs/DEVELOPMENT.md) · [Third-party software](docs/THIRD_PARTY.md) · [Status](docs/STATUS.md)

## Contributing

Bug reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains the rules and checks, and the [code of conduct](CODE_OF_CONDUCT.md) applies everywhere in the project. Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## License and maintainer

BakuDB is released under the [MIT license](LICENSE). Licenses of the software it uses are listed in [docs/THIRD_PARTY.md](docs/THIRD_PARTY.md).

Maintained by Charles, [TechWithBaku](https://www.techwithbaku.app/) · [GitHub](https://github.com/agbakwucharles)
