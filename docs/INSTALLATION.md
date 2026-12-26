# Installation

BakuDB has no published downloads yet. `yarn tauri build` creates an installer for the system it runs on, in `target/release/bundle`.

| System | Formats | Needs |
| --- | --- | --- |
| macOS 12 or later, Apple silicon or Intel | `.dmg` | Nothing else |
| Linux x86-64 with glibc 2.35 or later | `.AppImage`, `.deb`, `.rpm` | WebKitGTK 4.1, and a Secret Service provider such as GNOME Keyring, KWallet or KeePassXC to store passwords |
| Windows 10 or later, x86-64 | NSIS `.exe`, `.msi` | WebView2, which the installer adds if it is missing |

Only the Apple silicon build has been run so far. See [STATUS.md](STATUS.md).

## Build requirements

All systems need [Rust](https://rustup.rs) 1.95 or later, Node.js 22 or later, and Yarn 1.

| System | Also install |
| --- | --- |
| macOS | Xcode Command Line Tools: `xcode-select --install` |
| Debian, Ubuntu | `sudo apt install build-essential curl file patchelf libwebkit2gtk-4.1-dev librsvg2-dev libayatana-appindicator3-dev` |
| Fedora | `sudo dnf install @development-tools curl file patchelf webkit2gtk4.1-devel librsvg2-devel libappindicator-gtk3-devel` |
| RHEL 10 | The Fedora packages. Some come from EPEL. |
| Windows | Visual Studio Build Tools with the C++ workload, and either [NASM](https://www.nasm.us) or `AWS_LC_SYS_PREBUILT_NASM=1` |

The commands for Linux and Windows follow [Tauri's list](https://v2.tauri.app/start/prerequisites/) and have not been tried for BakuDB yet.

## Backup tools

SQLite backups are built in. For the others, BakuDB runs the database's own programs:

- **PostgreSQL:** `pg_dump` and `pg_restore`. The version must be at least as new as the server.
- **MySQL, MariaDB:** `mysqldump` or `mariadb-dump`.

BakuDB looks in `PATH` and in the usual folders. If it does not find them, choose their folder in Settings.

## Passwords on Linux

Passwords are saved through the Secret Service. On a minimal desktop without one, BakuDB still works but asks for the password each time, because it never writes passwords to a file.

## Signing

Builds are not signed or notarized unless you supply certificates.

- **macOS** blocks an unsigned download. After you have checked the file's checksum, open it from System Settings → Privacy & Security → Open Anyway. To sign, set the [Tauri signing variables](https://v2.tauri.app/distribute/sign/macos/) before building.
- **Windows** SmartScreen warns about unsigned installers. See [Tauri's Windows signing guide](https://v2.tauri.app/distribute/sign/windows/).

## Your data

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/app.techwithbaku.bakudb` |
| Linux | `~/.local/share/app.techwithbaku.bakudb` |
| Windows | `%APPDATA%\app.techwithbaku.bakudb` |

It holds the SQLite file with your profiles, saved queries and history, the SSH host keys you confirmed, and the `logs` folder. To uninstall completely, delete the connections inside BakuDB first, which removes their stored passwords, then remove the app and this folder.
