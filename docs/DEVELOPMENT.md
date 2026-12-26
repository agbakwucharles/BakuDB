# Development

## Set up

Install the build requirements for your system from [INSTALLATION.md](INSTALLATION.md#build-requirements). Then:

```sh
yarn install
yarn tauri dev
```

Rust compiles against `dist`, so run `yarn build` once before running `cargo` commands on their own.

## Checks

| Command | What it covers |
| --- | --- |
| `yarn lint`, `yarn test`, `yarn build` | Interface. The build includes the type check. |
| `cargo fmt --all --check` | Format |
| `cargo clippy --workspace --all-targets -- -D warnings` | Backend lint |
| `cargo test --workspace` | Backend |
| `cargo test -p bakudb --lib -- --ignored system_store` | The real credential store of your system. It adds one entry and removes it. |
| `yarn e2e` | The real interface against the real backend and real databases |

### Database tests

The tests start their own servers on loopback, with data in a temporary folder, and stop them at the end. They never connect to a server that is already running. Tell them where the programs are:

| Variable | Folder with |
| --- | --- |
| `BAKUDB_TEST_PG` | `initdb`, `postgres`, `pg_dump`. Needs the contrib extensions. |
| `BAKUDB_TEST_MYSQL` | `mysqld`, `mysqldump` |
| `BAKUDB_TEST_MARIADB` | `mariadbd`. The MySQL tests then run against MariaDB instead. |
| `BAKUDB_TEST_REDIS` | `redis-server` |
| `BAKUDB_TEST_MONGO` | `mongod` |

Without a variable, `PATH` is searched. A test whose server is missing prints `SKIPPED` and passes, unless `BAKUDB_TEST_REQUIRE` is set, as it is in CI. The tunnel test also needs `sshd`, `ssh-agent` and `ssh-keygen`.

```sh
BAKUDB_TEST_PG=/usr/lib/postgresql/18/bin cargo test -p bakudb-core --test postgres
```

### End-to-end tests

```sh
yarn build
cargo build -p bakudb --features devbridge --example devbridge
npx playwright-core install chromium
yarn e2e                  # everything
yarn e2e editing backup   # only these steps
```

`devbridge` runs the backend without a window and serves the interface over loopback HTTP, so a browser can drive it. It is an example target behind a feature flag and is never part of a release. Set `BAKUDB_SHOTS` to a folder to keep screenshots, and `BAKUDB_BROWSER_ENGINE=webkit` to test the engine that macOS and Linux use.

`node e2e/dev.mjs` starts the same servers with sample data and keeps them running, to look around by hand.

### Other systems

Clippy can check the code for another system after `rustup target add`, for example with `--target x86_64-unknown-linux-gnu`. The C parts need a cross compiler for that system.

## Add a command

1. Write it in `src-tauri/src/commands`, and check its input there.
2. Add it to `command_list.rs`, to `lib.rs`, and as `allow-<name>` to `capabilities/main.json`. A test fails if one is missing.
3. Add its types to `src/lib/types.ts`.

## Add a setting

Add the field, its default and its limits to `settings.rs`, then to `Settings` in `src/lib/types.ts` and to `SettingsTab.tsx`. Older installations pick up the default.

## Change the local database

Add a new file to `src-tauri/migrations` and register it in `store.rs`. Never edit a migration that was released.

## Release

1. Update the version in `Cargo.toml` and `package.json`, and update `CHANGELOG.md`.
2. Push a tag such as `v0.1.0`. The release workflow builds the installers and creates a draft release with checksums.
3. Install and try the files on each system before you publish the draft.
