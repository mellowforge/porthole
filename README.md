# Porthole

A fast Mac app for a quick look into your databases.

Porthole is for the everyday database jobs: browse the structure, view and edit data, run queries, and export the results. It is not an IDE: there is no schema designer and no migration tooling.

![Connection form and saved connections](docs/images/connections.png)

![A table in Data view, with a filter box and paging](docs/images/table.png)

![The Structure view: columns and indexes](docs/images/structure.png)

![A query tab with results](docs/images/query.png)

## Supported databases

|                         | PostgreSQL                     | MySQL / MariaDB                | SQLite                         | MongoDB                                 |
| ----------------------- | ------------------------------ | ------------------------------ | ------------------------------ | --------------------------------------- |
| Tested with             | 11 and 17                      | MySQL 8.4, MariaDB 11.4        | Bundled SQLite                 | 6.0 and 8.0                             |
| Browse                  | Tables, views                  | Tables, views                  | Tables, views                  | Collections, views                      |
| Functions, procedures   | Listed in the sidebar          | Listed in the sidebar          | Not applicable                 | Not applicable                          |
| Structure               | Columns, indexes, foreign keys | Columns, indexes, foreign keys | Columns, indexes, foreign keys | Sampled fields, indexes                 |
| Filter, sort, paging    | Yes                            | Yes                            | Yes                            | Yes                                     |
| Edit rows               | Yes                            | Yes                            | Yes                            | Yes                                     |
| Query tabs              | SQL                            | SQL                            | SQL                            | A subset of mongosh                     |
| Export CSV / JSON       | Yes                            | Yes                            | Yes                            | Yes                                     |

Notes:

- Editing needs a primary key (`_id` on MongoDB). Tables without one, and views, open read-only.
- Edits stay pending until you save, and **Show SQL** previews the statements first. Changes are saved in one transaction. A MongoDB server without transactions, such as a standalone server, applies them one at a time and tells you if it stops partway.
- MongoDB columns come from a sample of documents. A CSV export has only the sampled fields; a JSON export has the whole document.
- MongoDB query tabs take `db.collection.method(...)` calls such as `find`, `aggregate`, `insertOne`, `updateMany` and `deleteMany`. Porthole parses these calls itself; the tab is not a JavaScript shell.

## Features

- **System appearance.** Porthole follows the Light or Dark setting in macOS System Settings → Appearance and updates open windows when it changes.
- **Environment tags.** Tag a connection Local, Staging or Production. A Production connection asks for confirmation before it writes, both when you save edits and when you run a query that looks like it changes data.
- **Read-only mode.** A per-connection setting. MongoDB has no read-only sessions, so there Porthole blocks writes itself.
- **Follow foreign keys.** In the Data grid, right-click an eligible cell and choose **Open referenced row**, or select the cell and use the button of the same name. With the keyboard, select the cell, press Shift+F10, then Enter. If several keys use the same cell, use the Up and Down arrows to choose the referenced table and column before pressing Enter. Press Escape to dismiss the menu and return focus to the grid. The action works on read-only connections and supports declared single-column keys in PostgreSQL, MySQL/MariaDB, and SQLite when a fetched integer, text, or UUID value can be matched exactly. The referenced table opens in a separate Data tab with the equality filter already applied. The tab label keeps the original filter, and pending edits in the source tab stay in place.
- **SSL/TLS.** From `disable` up to `verify-full` for server connections.
- **SSH tunnels.** Reach PostgreSQL, MySQL, and MariaDB through a bastion. Use an SSH agent or private key file and verify the bastion’s host key in the connection form.
- **Saved queries with `:params`.** Write `where status = :status`, fill in the value, and save. The values are remembered.
- **History.** ⌘Y lists past runs, grouped by day. Click one to reopen it in a new tab.
- **Search everything.** ⌘K finds tables, saved queries, connections and actions.
- **Multiple windows.** ⇧⌘N opens another window, so you can work on several connections at once.

## Not yet

- SQL Server

## Install

### macOS (stable)

1. Download the universal DMG for the latest stable macOS release. [Porthole releases](https://github.com/mellowforge/porthole/releases)
2. Quit Porthole if it’s running, then open the DMG and drag Porthole to Applications. If Finder asks, replace the existing app.

Porthole needs macOS 13.3 or later. The build is universal (Apple Silicon and Intel), signed and notarized.

#### Update Porthole

Automatic updates start with Porthole 1.4.0. If you have an earlier version, install the first updater-enabled stable build or a later stable build from its DMG when available.

Porthole checks once when it launches and only shows a prompt if it finds a newer stable version. Choose **Porthole → Check for Updates…** to check again and see the result, including when you’re up to date or the check fails. When an update is available, choose **Later** to keep working or **Download and Restart** to install it. Porthole verifies the download first, then asks you to resolve pending edits and open transactions in each window. You can cancel the restart from those prompts. Any saves or commits you already completed still apply. Porthole restarts after the installation succeeds.

If an update fails, retry from the menu or quit and replace the app from the latest stable DMG. If the failure dialog gives you a path to a saved copy of the previous app, you can quit and move that copy back to the destination shown in the dialog. Replacing the app keeps your profiles and Keychain entries. Before trying an older version, quit and back up your app data. To roll back after a data format change, use a snapshot taken before the update.

### Windows and Linux (testing only)

The [Porthole 1.3.0 prerelease](https://github.com/mellowforge/porthole/releases/tag/v1.3.0-testing) includes checksums for both downloads.

- [Windows x64 installer (unsigned, testing only)](https://github.com/mellowforge/porthole/releases/download/v1.3.0-testing/Porthole_1.3.0_x64-setup.exe)
- [Linux amd64 `.deb` (testing only)](https://github.com/mellowforge/porthole/releases/download/v1.3.0-testing/Porthole_1.3.0_amd64.deb)

To upgrade a testing build, quit Porthole and run the newer installer on Windows or install the newer `.deb` with `apt` on Linux.

## Where your data lives

Connection profiles, saved queries, query history and open tabs are stored in:

```
~/Library/Application Support/io.github.mellowforge.porthole/app.db
```

Passwords are stored in the macOS Keychain under the service `io.github.mellowforge.porthole`. They are never written to `app.db`.

## Connect through SSH

Enter the database host and port as reachable from the bastion. Open **SSH tunnel**, enable it, and enter the bastion’s address and SSH username. Select **SSH agent** to use the agent available to Porthole via `SSH_AUTH_SOCK`, or choose a private key file. With an encrypted key, you can enter its passphrase when prompted and optionally remember it in Keychain.

On macOS, enable the SSH agent in 1Password and select **1Password SSH agent** in Porthole. Approve the signing request in 1Password if prompted. The private key stays in 1Password.

Use **Test connection** to verify the setup. On first contact, compare the bastion’s SHA-256 fingerprint with the one supplied by your administrator. Porthole remembers the approved fingerprint. If it changes, verify the replacement with your administrator before entering it in the confirmation prompt. Database SSL/TLS settings still apply to the database connection through the tunnel.

## Building from source

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
