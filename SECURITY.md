# Security policy

## Report a vulnerability

Please do not open a public issue. Use **Security → Report a vulnerability** on the GitHub repository, which starts a private conversation with the maintainers. Include the version, the system, the steps, and what an attacker could gain.

We aim to reply within a week. Fixes go into the latest release. Older versions are not patched.

## What BakuDB protects

| Area | Approach |
| --- | --- |
| Credentials | Stored in Keychain, Windows Credential Manager or Secret Service, and wiped from memory after use where the drivers allow it. The interface can set them but never read them back. |
| Interface | The window may only call BakuDB's own commands, listen to events, set the title bar theme and close itself. It has no direct file, shell, dialog, clipboard or network access. A content security policy blocks remote code. |
| Files | The interface can only read or write files that you chose in a system dialog, or a backup that BakuDB made. |
| Connections | TLS checks the certificate and host name unless you choose otherwise. SSH host keys must be confirmed once, and a changed key is refused. Tunnels listen on `127.0.0.1`. |
| Statements | Values are bound parameters and names are quoted. Generated changes are shown before they run. |
| Read-only profiles | The database session itself is set to read-only where the engine offers that, and BakuDB refuses its own changes. |
| Backup tools | Started directly, never through a shell. Passwords are passed in a private temporary file, never as an argument or environment variable. |
| Imports | Files are read as data in limited portions. Values are checked against the column types, and formulas are not evaluated. |
| Logs | Kept on this computer, limited in size, with credentials masked. Queries are not logged. |
| Privileges | Runs as a normal user and never asks for administrator rights, on the computer or in the database. |

## Known limits

- **Local data is not encrypted.** Connection profiles without their passwords, the text of open tabs, saved queries and the query history are in an SQLite file. Anyone who can read your user files can read them. Use full-disk encryption, and turn off the history if your queries contain sensitive values.
- **Passwords inside SQL.** BakuDB removes them from the history when they follow `PASSWORD` or `IDENTIFIED BY`. It cannot recognize every secret in a query. Mark a tab as private for such work.
- **Read-only is not a permission.** Someone who writes SQL can end a read-only session setting, and functions can have effects outside a transaction. Use a database user that may only read.
- **Warnings about dangerous SQL are a best effort.** They look at the text of a statement and can miss things.
- **Backups are not encrypted.** They contain your data as it is.
- **Release files are not signed yet.** See [docs/INSTALLATION.md](docs/INSTALLATION.md#signing).
- **Linux builds** use `zbus_names` and `zvariant` for D-Bus, which are marked as unmaintained. No vulnerability is known in them.
