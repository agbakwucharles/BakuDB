# Contributing

Bug reports, reports about database versions and providers, and pull requests are welcome.

## Before you start

- For anything larger than a fix, open an issue first so we can agree on the approach.
- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) explains setup and tests. [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains where code belongs. [docs/ADAPTERS.md](docs/ADAPTERS.md) explains how to add a database.

## Rules that do not bend

1. **No made-up data.** A value the database did not report is shown as unavailable, not as zero. Estimates are labeled as estimates. Relationships that were drawn by hand never look like foreign keys.
2. **Nothing changes unseen.** A generated statement that changes data or structure is shown first. If it destroys something, it also needs a confirmation. Migrations are never applied automatically.
3. **Nothing is repeated silently.** If a connection breaks while a statement runs, the user learns that its outcome is unknown. BakuDB does not try again.
4. **Secrets stay in the credential store.** Never in the local database, logs, errors, program arguments or test fixtures.
5. **Values are parameters, names are quoted.** No SQL is built by pasting user input into text.
6. **Nothing contacts the internet** other than the servers the user entered.
7. **Tests never use a real database.** They start their own servers on loopback and throw them away.

## Pull requests

Run these first. CI runs the same checks.

```sh
yarn lint && yarn test && yarn build
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Database tests skip themselves if a server is not installed. [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md#database-tests) explains how to run them all. If you changed an adapter, say which database versions you tested. If you changed platform code, say which systems you ran it on.

Keep each pull request to one change and add a test for it.

By contributing you agree that your work is released under the MIT license, and you agree to the [code of conduct](CODE_OF_CONDUCT.md).
