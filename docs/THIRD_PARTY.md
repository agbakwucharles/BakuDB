# Third-party software

BakuDB is MIT licensed. The app is built from the packages below and what they depend on. `Cargo.lock` and `yarn.lock` pin the exact versions.

The full list, with every license text, comes from:

```sh
node scripts/licenses.mjs > THIRD_PARTY_LICENSES.txt
```

The release workflow attaches this file to each release. It covers all supported systems, so it lists some packages that a single installer does not contain.

## Direct dependencies

| Package | Used for | License |
| --- | --- | --- |
| Tauri and its dialog, clipboard and single-instance plugins | Desktop shell | MIT or Apache-2.0 |
| tokio-postgres | PostgreSQL | MIT or Apache-2.0 |
| rusqlite, with SQLite | SQLite, and BakuDB's own storage | MIT, public domain |
| mysql_async | MySQL, MariaDB | MIT or Apache-2.0 |
| redis | Redis | BSD-3-Clause |
| mongodb, bson | MongoDB | Apache-2.0, MIT |
| russh | SSH tunnels | Apache-2.0 |
| rustls, with aws-lc and ring | TLS | Apache-2.0, ISC or MIT, and others |
| keyring, zeroize | Credentials | MIT or Apache-2.0 |
| Tokio, futures, async-trait, serde, time and other utilities | Runtime | MIT or Apache-2.0 |
| csv, calamine, rust_xlsxwriter, encoding_rs | Import and export | MIT, Apache-2.0, BSD-3-Clause, Unlicense |
| Monaco Editor | SQL editor | MIT |
| React, React Flow, Dagre, Recharts, TanStack Table and Virtual, Radix UI, Zustand | Interface | MIT |
| sql-formatter | Formatting | MIT |
| Tailwind CSS, tailwind-merge, clsx, class-variance-authority | Styling | MIT, Apache-2.0 |
| Lucide | Icons | ISC |

The components in `src/components/ui` follow the design of [shadcn/ui](https://ui.shadcn.com) (MIT).

`pg_dump`, `pg_restore`, `mysqldump` and `mariadb-dump` are not part of BakuDB. It uses the ones that are installed.

## Licenses with extra conditions

- **MPL-2.0:** `cssparser`, `cssparser-macros`, `dtoa-short`, `selectors` and `option-ext`, which Tauri uses. BakuDB does not modify them. Their source is on [crates.io](https://crates.io).
- **CDLA-Permissive-2.0:** `webpki-roots` and `webpki-root-certs`, lists of certificate authorities.
- **Unicode-3.0:** the ICU4X data packages.

No dependency is available only under the GPL, LGPL or AGPL.
