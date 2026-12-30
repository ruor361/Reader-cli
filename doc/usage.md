# Usage reference

[Back to README](../README.md)

Complete the [first-run bookshelf setup](../README.md#quick-start) before
importing or opening a file. Quote paths, titles, labels, and queries containing
spaces. Commands below use an installed `reader`; from source, replace it with
`cargo run --` (see [Development](development.md)).

## CLI commands

```text
reader --help
reader
reader setup
reader <file>
reader import <file> [--open]
reader add <file> [--open]
reader list
reader shelf
reader network
reader network configure <url> [--username <name>] [--ca-certificate <file>]
reader network login [--check]  (Windows)
reader network logout           (Windows)
reader network off
reader network shelves
reader network select <shelf>
reader network list [--shelf <shelf>]
reader kosync auto [--interval <seconds> | --off]
reader kosync check
reader kosync status <book-id-or-title>
reader kosync pull <book-id-or-title> [--force]
reader kosync push <book-id-or-title> [--force]
reader open <book-id-or-title>
reader resume
reader remove <book-id-or-title> [--delete-file]
reader search <book-id-or-title> <query>
reader bookmark add <book-id-or-title> <label>
reader bookmark list <book-id-or-title>
reader bookmark goto <book-id-or-title> <bookmark-id>
reader bookmark delete <book-id-or-title> <bookmark-id>
reader refresh [directory]
reader shelf refresh [directory]
reader export [book-id-or-title] [--format json|csv] [--output <file>]
```

`add` aliases `import`; `shelf refresh` is the older spelling of `refresh`.
`import` opens the book only with `--open`; a direct file open imports and then
starts reading. `resume` opens the most recently recorded book. Bare `reader`
opens guided setup on a new interactive profile and the shelf on a configured
profile. Agent mode retains its resume behavior. Use `reader shelf` to go
straight to the bookshelf without running setup.

Book selection accepts an exact ID, a unique ID prefix, or a case-insensitive
title substring. Ambiguous selections fail. Bookmark IDs accept unique prefixes.
`reader list` prints the first 12 characters of each book ID.

CLI search prints up to 25 matches with section, percentage, and preview.
`bookmark add` uses the book's saved position. `bookmark goto` updates the
position and opens the reader.

`remove` removes the local library entry and its sidecar. `--delete-file` also
requests removal of the book file, subject to the managed-folder checks in
`src/main.rs`. A later refresh can re-add a book file left in the bookshelf.

## Reader controls

| Key | Action |
| --- | --- |
| `j` / `Down` / `Space` / `PageDown` | Next screen |
| `k` / `Up` / `PageUp` | Previous screen |
| `a` | Start or pause auto reading |
| `=` / `+` | Speed up auto reading |
| `-` | Slow down auto reading |
| `g` | Go to a percentage |
| `Home` | Go to the beginning |
| `End` / `G` | Go to the end |
| `t` | Browse the table of contents |
| `/` | Search within the book |
| `n` / `N` | Next / previous search result |
| `S` | Browse search results list |
| `b` | Add a bookmark at the current position |
| `B` | Browse bookmarks list |
| `[` / `]` | Narrow / widen reading text width by 2 columns |
| `\` | Reset reading text width to auto |
| `i` | Toggle immersive mode (hide header/footer) |
| `o` | Toggle page overlap context (1-line context on page turn) |
| `M` | Show book information |
| `s` | Show or hide reading progress |
| `p` | Toggle Agent Terminal Mode (legacy Discreet Mode) |
| `F12` | Fold reading output / return |
| `?` / `F1` | Show available shortcuts |
| `q` / `Ctrl+C` | Save and quit |

A screen is the text visible at the current terminal size. Saved progress and
bookmarks use section-relative Unicode character positions, so resizing the
terminal or changing the text width does not change the saved location.

Press `a` in either reading mode to start or pause auto reading. The default
interval is 30 seconds per screen. Press `=` or `+` to shorten the interval by
5 seconds, or `-` to lengthen it by 5 seconds. The interval ranges from 5 to 120
seconds per screen and is saved as `auto_read_seconds` in `configuration.json`.
The first three automatic turns after each start show the seconds remaining.
After the third turn, the footer shows the configured interval.
The timer restarts after a speed change, manual page turn, or resize. Auto reading
waits while a dialog or command prompt is open or the output is folded, and stops
after the final screen.

Full-screen turns record the previous screen's visible time in milliseconds,
new text size, source positions, and turn direction under `sync/page-turns/`.
Records distinguish manual and automatic turns and include the configured
interval when auto reading is active. `text_chars` counts non-whitespace Unicode
characters and excludes the repeated context line. Time spent in dialogs,
the Agent prompt, or folded output is excluded. Scrolling by lines and jumping
to a location start a fresh measurement if they change the displayed text.
The records stay on this device.

Searching (`/`) highlights matches in the reading view using terminal semantic
colors, distinguishing the current active match (bold reversed style) from
secondary matches on the same screen (accented and underlined). Full Unicode
and CJK substrings as well as multiline matches are accurately highlighted.
Pressing `S` opens an overlay modal listing all search matches with index,
section title, and surrounding context preview; navigate with `j`/`k`/arrows
and press `Enter` to jump directly to any match.

Press `[` / `]` to narrow or widen the reading text width by two terminal
columns, or `\` to restore the automatic maximum of 60 columns (30 full-width
Chinese characters). Ordinary reading centers the text column. Agent Terminal
aligns prose to the left with a default three-column inset. Both views shrink
the text column to fit smaller windows. Width changes take effect immediately,
keep the current source position visible, and save the override as `text_width`
in `configuration.json`.

### Paragraph layout

Both modes recognize EPUB paragraphs and preserve explicit line breaks. Titles
are bold, quotations and list items have distinct insets, and inline emphasis
follows the EPUB markup. XHTML source formatting newlines within prose flow with
the surrounding text. Plain text and PDFs use the blank lines in the extracted
text to identify natural paragraphs.

The default `paragraph_style` is `"spacing"`. Set `paragraph_spacing` to a value
from 0 to 2 to control the minimum gap in the ordinary reader. Agent mode uses
its existing `agent_typography.paragraph_gap` setting. Both gaps default to one
row. Set `paragraph_style` to `"indent"` in `configuration.json` to indent the
first line of prose by four terminal columns (two full-width Chinese
characters) in both modes. Authored blank lines and indentation remain visible.

```json
{
  "text_width": null,
  "paragraph_style": "spacing",
  "paragraph_spacing": 1,
  "agent_typography": { "margin": 3, "paragraph_gap": 1 }
}
```

Press `i` to toggle immersive mode, hiding the top status bar and bottom HUD
so the entire screen height is dedicated to reading text. Search, table of
contents, and help overlays remain fully accessible and pop up on demand.

Press `o` to toggle page overlap context. When enabled, turning to subsequent
screens within a chapter retains the final line of the previous screen at the top
in a dimmed/muted style, preserving reading flow without re-hunting for sentence
starts. The saved reading position always anchors precisely to the first line of
new content, ensuring strictly monotonic progress and stable bookmark locations.
Cross-chapter page turns do not overlap preceding sections, and narrow viewports
(height < 4) gracefully fall back to full-page pagination.

Press `b` to save a bookmark at the current reading position. Press `B` to open
the bookmarks list modal, displaying all saved bookmarks with section title,
percentage, and text snippet. Navigate with `j`/`k`/arrows, press `Enter` to jump
to the bookmark, press `d` to delete the selected bookmark, or `Esc` to close.


## Agent Terminal Mode (current implementation)

Press `p` to toggle Agent Terminal view (or launch directly via `reader -a / --agent <FILE>`).
When Agent Terminal Mode is enabled in your configuration, `reader` without
arguments resumes the most recently opened book. `reader --agent` explicitly
starts in Agent mode, and `reader shelf` opens the book picker.

In Agent Terminal mode:
- The session displays a simulated transcript for the `work-proj` workspace, with tool results that wrap to fit the terminal. The current local read appears directly above the response.
- **Customizable activity area**:
  - CLI: `reader --agent-lines <N> <FILE>` (or `--discreet-lines <N>`) reserves a specific number of rows above the response.
  - Interactive: Type `:lines <N>` to adjust the activity area, or `:lines auto` to size it from the terminal height.
  - Persistent: Save `agent_lines` in `configuration.json`.
- Press `t` or enter `:jump` to jump to a numbered entry from the table of
  contents. Type its number or use `j`/`k` or the arrow keys to select it.
  Press `Enter` to jump or `Esc` to cancel. The selector shows entry numbers only.
- Press `F12` to show simulated command output in the response area. The session banner, activity, and footer keep their positions. Press `F12` again to restore the exact reading position.
- **Controls**: `j`/`k` scroll 2 lines, `Space`/`PageDown` screen forward with visual overlap, `b` saves checkpoint, `v` toggles density (`Comfortable` / `Inspect`), `:` opens command prompt (`:density`, `:lines`, `:checkpoint`, `:fold`, `:normal`, `:help`, `:quit`).

### Read typography

From the Windows workspace, `Start-Reader.ps1` opens the **Reader Chinese
Reading** profile when installed and resumes the most recently opened book in
Agent mode. Use `Start-Reader.ps1 -Shelf` for the book picker or `Start-Reader.ps1
-Network` for the network shelf.

In Agent Terminal Mode, enter `:layout 3 1` to inset prose by three columns from
the left and keep a minimum one-row gap in spacing mode. This margin also
reserves room on the right when the text column fills a narrow window. Margin
ranges from 0 to 12 columns and shrinks when space is limited. The paragraph gap
ranges from 0 to 2 rows. Typing `:layout auto` restores the defaults of three
columns and one row. Both settings are saved under `agent_typography` in
`configuration.json`.

The terminal profile controls the font face, point size, and physical spacing
between cells. In Windows Terminal, start with this `font` configuration for a
Chinese reading profile. `NSimSun` is the fixed-width variant of SimSun.
See [Windows Terminal appearance settings](https://learn.microsoft.com/windows/terminal/customize-settings/profile-appearance)
and the [cell sizing settings](https://github.com/microsoft/terminal/discussions/15406).

```json
{
  "font": {
    "face": "NSimSun",
    "size": 14,
    "cellWidth": "54%",
    "cellHeight": "145%"
  }
}
```

## Shelf controls

The shelf shows title, author, progress, last-opened time, bookmark count, and
missing-file status. After a launched reader quits, you return to the shelf.

| Key | Action |
| --- | --- |
| `j` / `k` / arrows | Move the selection |
| `g` / `G` | Go to the first / last book |
| `PageDown` / `PageUp` | Move by 10 books |
| `Enter` | Open selected book (or download & read remote book) |
| `r` | Resume the most recently opened book |
| `i` | Import a book by pasting or typing its path |
| `/` | Filter by title or author |
| `s` | Sort by recent activity, title, or progress |
| `w` | Cycle view filter (all / local / cloud) or connect network |
| `R` | Sync network bookshelf |
| `d` | Start removal of the selected book with confirmation |
| `?` / `F1` | Show shelf help |
| `q` / `Esc` / `Ctrl+C` | Quit |

## Managed bookshelf

Pass an existing folder to `reader refresh <directory>` once to save
`bookshelf_dir`. Later `reader refresh` uses that folder. In the shelf, `i`
guides you through setup if no folder is configured.

Imports validate the source, deduplicate by content, and copy into the managed
folder while preserving the original. A sibling sidecar uses the full filename
plus `.json`: `book.epub` has `book.epub.json`. It contains portable metadata,
progress, content metrics, and bookmarks, without machine-local absolute paths
or missing-file state.

Refresh recursively reconciles supported files, sidecars, and the local
library. It restores state from sidecars when a local entry is absent, marks
missing files, recognizes restored files, and removes orphan book sidecars
that have neither a book file nor a retained library entry.

## Configuration and data paths

Default paths are resolved in `src/paths.rs`:

1. If the `HOME` environment variable is set and `HOME/.config` already exists,
   Reader uses `HOME/.config/reader/` on any platform.
2. Otherwise it uses the platform directory from `dirs::config_dir()` plus
   `reader`, typically `~/.config/reader` on Linux,
   `~/Library/Application Support/reader` on macOS, or `%APPDATA%\reader` on Windows.

| Location relative to the config directory | Purpose |
| --- | --- |
| `configuration.json` | Display settings and bookshelf configuration |
| `library.json` | Machine-local library, paths, progress, and bookmarks |
| `sync/manifest.json` | Reading-journal schema version |
| `sync/reading-events/<book-id>/<event-id>.json` | Reading-session records |
| `sync/bookmark-ops/<book-id>/<operation-id>.json` | Bookmark add/delete operations |
| `sync/page-turns/<event-id>.json` | Local per-screen timing and text size |

Common settings (a partial example; omitted fields use defaults):

```json
{
  "show_progress": true,
  "discreet_mode": false,
  "mouse_support": false,
  "text_width": null,
  "bookshelf_dir": null
}
```

Set `text_width` to a maximum text width in terminal columns, or leave it
`null` for the default maximum of 60 columns. Colors inherit the terminal's
foreground, background, and ANSI palette. Use `refresh <directory>` to configure
the bookshelf rather than leaving `bookshelf_dir` at `null`.

Legacy `privacy_mode` input is accepted as `discreet_mode`; when both are present,
`discreet_mode` takes precedence. The removed `theme` key is ignored. Configuration
and library writes use atomic replacement.

## Folder synchronization

Reader mirrors the reading and bookmark journals from the local `sync/` directory
to `<bookshelf_dir>/.reader/` using the same structure. Configure an external
folder-sync tool to synchronize the bookshelf, including its hidden `.reader`
folder, book files, and sidecars. This synchronization uses filesystem access;
the separate network bookshelf is described below.

Reading events contain `book_id`, UTC `started_at`/`ended_at`, and stable
`start_position`/`end_position`. Active sessions checkpoint every 60 seconds and
become idle after 15 minutes without activity. A session's event file is updated
as reading continues; bookmark operations are separate UUID-named records.

Reconciliation merges journals, restores the latest reading position by event
time, and materializes bookmarks into the local library. A deletion wins over an
addition for the same bookmark ID. Mirror failures are reported as warnings;
local saves can still succeed. Run `reader refresh` after book files have been
added, removed, restored, or synchronized on another machine.

### Multi-device sync and version upgrades

Reader coordinates use versioned parsing (`v2`):
- TXT books use conservative chapter splitting and keep continuous paragraphs.
- EPUB books preserve inline formatting tags without breaking into extra lines.

When synchronizing across multiple machines, upgrade all Reader clients to the
latest version. If an older client writes legacy `v1` session events, newer
clients automatically migrate incoming coordinates to `v2` before updating local
progress, preventing legacy coordinates from corrupting reflowed book state.

## Export

```sh
reader export --output events.json
reader export "Book title" --format csv --output events.csv
```

The default format is JSON; omit `--output` to write to stdout. Exports contain
raw reading events, optionally filtered to one book. JSON contains an array of
the five event fields. CSV uses these columns:

```text
book_id,started_at,ended_at,start_section_index,start_char_offset,end_section_index,end_char_offset
```

Exports represent recorded sessions rather than an aggregated reading report.

## Network bookshelf (Calibre-Web / Calibre-Web Automated)

Configure a server once, and `reader shelf` unifies local and remote books with default sorting by recent reading activity:

```sh
reader network configure https://books.example --username YOUR_USERNAME
reader shelf
```

The unified shelf automatically combines local books with network books and sorts them by `Recent`: books with local reading history are placed first in descending order of last opened time, followed by unread local books and remote books sorted alphabetically. Network books are deduplicated against local books (matching title and author) and labeled with a `NET` status. Press `Enter` on any remote book to download and import it in the background, then launch reading immediately. When you exit reading, the book becomes a local book with fresh reading progress and appears at the top of your recent list.

Press `w` in the shelf to cycle between view filters: `all` (combined), `local` (local books only), and `cloud` (remote books only). Press `R` to sync and refresh the remote catalog. Run `reader network off` to disable network loading.

The address may be the website root or its `/opds` endpoint, including a reverse
proxy subpath. The server must enable OPDS and grant the account download access.
When authentication is required, Reader asks for the password with hidden input
before entering the network view, unless credentials were supplied through
environment variables, a local `.env` or Windows Credential Manager. It stores the configured address,
username, and view switch; it never copies the password into `configuration.json`.
The switch is remembered for the next launch.

Downloads are validated and imported into the existing
local `bookshelf_dir` (set with `reader refresh <DIR>`). Local reading progress and
bookmarks keep working after download, including offline reading. The OPDS shelf only issues GET
requests. Use [KOSync](#cwa-kosync) separately for progress.

EPUB is preferred, followed by TXT and PDF. Books offered only as MOBI/AZW3 remain
visible with an `Unsupported` label and need conversion in Calibre. Scanned PDFs
still require OCR. Download size is limited to 256 MiB.

For HTTPS with a private CA, provide a trusted PEM root certificate:

```sh
reader network configure https://books.example --ca-certificate /path/to/root.pem
```

Reader validates HTTPS certificates and sends login credentials only over HTTPS.
OPDS links and redirects must stay on the configured server origin.
For temporary overrides, use `READER_NETWORK_URL`, `READER_NETWORK_USERNAME`,
`READER_NETWORK_PASSWORD`, and `READER_NETWORK_CA_CERT`. Password overrides are
optional; interactive hidden input avoids placing a password in shell history.
`reader network` starts directly in the network view;
Use **b** in the connected bookshelf to pick a collection. Move with arrows
or j/k, press Enter to remember your choice, or Esc to cancel. R refreshes
the choices and books. A selected collection keeps server order and shows
only its members, including matching local copies. Select All books to
restore the combined view. Use `reader network off` for local-only reading.

```sh
reader network shelves
reader network select rated
reader network list
reader network list --shelf new
reader network select shelf:7
reader network select magic:12
reader network select all
```

Use the actual keys from `shelves` or a unique title fragment. The star
marks the current selection. `rated` resolves the visible Highly Rated
magic shelf, so CWA decides the rating threshold. `new` uses the first
50 unique entries from /opds/new. `--shelf` overrides one listing only.
If an owner removes or restricts a shelf, reselect a visible one with b.
An OPDS account can only see its own shelves and shared ones.

Reader loads `.env` from the current working directory, falling back to the
executable's directory. Use `READER_ENV_FILE` to select a file explicitly.
For an installed executable, save a fixed path once so it works from any directory:

```sh
reader network configure https://books.example --env-file /absolute/path/to/.env
```

The explicit `READER_ENV_FILE` override takes precedence over this saved path;
without either, Reader checks the working directory and executable directory.
The file can use standard `READER_NETWORK_*=VALUE` lines or a JSON object:

```json
{
  "username": "your-username",
  "password": "your-password"
}
```

JSON also accepts `url` and `ca_certificate`, or the equivalent
`READER_NETWORK_*` names. A final trailing comma is accepted. Process environment
variables take precedence over `.env`, which takes precedence over ordinary
connection configuration. `.env` and `.env.*` are ignored by Git; `.env.example`
contains placeholders only. Reader does not print file contents or passwords.

Libraries from older local builds may contain `Mobi` records. Those records and
their reading data are preserved; opening MOBI files still requires conversion.

### Guided setup

Run `reader setup` to configure a CWA account in a terminal. For a new profile,
enter the HTTPS server address and press Enter to move to the username.
With a saved address, the form opens on the username. Check the destination
before entering a password. Type to replace a prefilled value, press Enter to
advance to the password, then Enter to verify, save and open the shelf.
Tab or the arrow keys move between fields. Use Left/Right or Space on toggles
and the shelf selector. Ctrl+U clears a field. Esc or Ctrl+C cancels before saving.

New profiles start with a blank server address and default to user `ruo`,
`~/Books`, the Highly Rated shelf and automatic progress sync every 60 seconds,
on open and on exit. The interval accepts 10–86400 seconds. Choose New or All instead,
or press b after setup to select an ordinary or magic shelf. If the selected
shelf is unavailable or the high-rating match is ambiguous, setup selects
the newest 50. Setup creates missing directories and refreshes the local
shelf. Use a dedicated book folder because refresh reconciles sidecars.

On Windows, saving the login is checked by default. A blank password reuses
the credential already saved for that endpoint and username. Unchecking
the box removes that account's saved password on successful setup. Other
platforms use a session-only password. Login is checked against OPDS and,
when enabled, KOSync before any settings are saved. Changing the server or
account clears typed passwords. Existing local reading history is shared
within the same OS profile, so use separate OS profiles for different readers.

The wizard replaces any saved credential-file path and turns off automatic
discovery of nearby `.env` files for the configured profile. Explicit
`READER_ENV_FILE`, `--env-file` and process overrides still apply. Remove
conflicting overrides before using the wizard. The manual commands below
remain available for script-based configuration.

### Remember a login on Windows

Configure the HTTPS server and username first. Run `reader network login` in
your terminal and enter the password at the hidden prompt. Reader checks
the OPDS feed and, when automatic sync is enabled, the CWA sync login.
Successful verification saves a generic credential in Windows Credential
Manager for the current Windows user on this PC. It is scoped to the
normalized OPDS endpoint and username. Reader never writes it into JSON
or the bookshelf. A password specified in the environment or credential
file takes priority. Remove that override before using the save command.

Use `reader network login --check` to test the stored login without prompting,
`reader network login` again to replace it, and `reader network logout` to
remove the saved entry for this endpoint and account. Logout leaves the
account on the server and any environment overrides unchanged.

## CWA KOSync

Enable KOReader Sync in Calibre-Web Automated (CWA). Configure Reader with the
HTTPS website or OPDS address described above. Reader derives the sibling
`/kosync` endpoint, preserving a reverse proxy prefix. In the Readest app,
enter the HTTPS address ending in `/kosync`, choose File Content, and use
the same CWA user and original file. No KOReader plugin is needed in Readest.
An account change does not move progress between accounts.

### Automatic progress

```sh
reader kosync auto
reader kosync auto --interval 120
reader kosync auto --off
```

The first command enables a 60-second interval. The second changes it to two
minutes (valid range 10 to 86400 seconds). The third disables automatic
exchange. This setting is saved in `network_library.kosync_interval_seconds`.
Apply it before opening the reader. The network shelf display toggle is separate.

- Opening a book starts one background worker for that book. When both
  sides report a write time, the more recently written position wins: a
  newer remote position is resumed, a newer local position is uploaded even
  if the remote percentage is further along. Without timestamps Reader
  favors the further position. A delayed response cannot jump the reader
  after navigation. Local progress ahead of CWA can be uploaded on open,
  including progress saved during an offline session.
- During reading the worker checks again after each interval. It uploads
  changed progress without forcing rewinds. Write times decide conflicts:
  the newer local or remote write wins, so a stale remote record cannot
  pin the position forever. An unexpected change from another device
  pauses conflicting updates for that session. Compare the positions with
  `kosync status` before reopening if you want to keep a rewind. Write-time
  comparisons assume reasonably synchronized device clocks.
- Local saving runs separately. Network failures retry on the next interval.
  Check credentials after a login rejection. On normal exit Reader saves
  locally first and waits up to two seconds for the final sync. No service
  runs when the reader is closed.
- Reader reuses an authenticated OPDS shelf connection. Opening a book
  directly uses a saved login when available, or prompts for a hidden password.
  Leave it blank to continue locally. The timer never prompts for credentials.

### Manual controls

Close the book on one device before switching to the other. Use `reader list`
to find the local book ID. For example, with a unique ID prefix:

```sh
reader kosync check
reader kosync status a1b2c3
reader kosync pull a1b2c3
reader open a1b2c3
reader kosync push a1b2c3
```

- `check` verifies the CWA login. `status` compares percentages after normal
  local journal reconciliation. Neither changes the remote position.
- `pull` adopts the remote position in the local journal and its configured
  mirror. A missing remote record leaves local progress alone. Pulling counts
  as recent activity with zero reading time.
- `push` checks the current remote position and sends progress only if it
  differs or no record exists. CWA can update the book's read status.
  With automatic sync disabled, only this command sends progress.
- Both directions guard against going backwards. After comparing positions,
  use `--force` only to allow an intentional rewind on the destination.
  CWA does not lock the record between the comparison and the write.
- EPUB and TXT positions exchanged with Readest use a fraction of the book.
  Reflow, edition and chapter sizes can shift the destination. Reader CLI
  also carries its own Unicode anchor for compatible local copies. PDF uses
  the physical page number, without an offset within the page.
- The client targets CWA's HTTPS Basic authentication and progress responses.
  It does not register accounts or sync highlights, notes or book files.
