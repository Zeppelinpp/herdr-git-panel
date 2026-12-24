# Herdr Git Panel

A Git sidebar for [Herdr](https://herdr.dev), with searchable branches, commit history, diffs, commits, push, and GitHub/GitLab merge requests. The panel follows your existing Herdr theme.

## Features

- **Branch comparison:** defaults to the current local branch. Search local and already fetched remote branches by name to choose another comparison. The panel never fetches automatically.
- **Working-tree changes:** browse unstaged, staged and untracked files. The selected file's diff appears directly below the file lists.
- **Review changes:** open a file browser beside a syntax-highlighted diff, switch between unified and side-by-side, and navigate files without closing the popup.
- **Browse MRs and PRs:** find requests with fuzzy search and preview descriptions and commit messages as Markdown.
- **Send a diff location to an agent:** select diff lines and press `p` to browse agents across all Spaces on the current Herdr server.
- **Committed changes:** see file statistics between the selected comparison branch and the current branch.
- **Commit history:** browse a colored branch/merge graph. Expand multiple commits independently to inspect their file statistics and diffs. History starts collapsed to leave more room for working-tree changes.
- **Commit:** enter a title and multiline description. Stage all changes, or commit only files already staged.
- **Create PR/MR:** choose the remote, source branch, target branch, title and description. After creation, a clickable `!MR number ↗` link appears beside Create PR/MR. The action buttons size to their text and move the PR/MR button and link onto a second row when space is limited. Push the source branch before creating the request.
- **Push:** push the current branch to the destination derived from the comparison branch. A confirmation shows the destination before pushing.
- **Automatic refresh:** local file and Git changes update the panel while preserving your draft, selection and expanded commits.
- **Follow worktrees:** the panel follows the last focused terminal in its tab when its working directory changes to another repository or worktree. Commit drafts are kept separately for each repository path.
- **Open with worktrees:** creating or opening a worktree workspace opens the panel beside its first pane without taking focus. Reopening a live workspace does not reopen a panel you closed.

### Panel preview

The panel combines branch selection, working-tree changes, commit controls, inline diffs, and commit history. Each commit shows its message, author, and date (`YYYY-MM-DD | HH:mm`) on two compact lines, with a colored graph for branch and merge relationships.

![Full Git panel preview](docs/panel-preview.png)

| Action | Shortcut |
| --- | --- |
| Open / close the panel | `Cmd+Shift+R` after setup |
| Jump between focus areas | `Tab` / `Shift+Tab` |
| Navigate rows and cross section boundaries | `j` / `k`, `↑` / `↓` |
| Scroll within the hovered list | Mouse wheel |
| Copy displayed text | Drag with the left mouse button; release to copy |
| Stage / unstage the selected changed file | `Space` |
| Discard all changes to the selected changed file | `d`, then `y` to confirm or `n` to cancel |
| Expand a commit / focus the selected diff | `Enter` |
| Open the review popup | `z` / `Shift+Enter` outside text inputs, or `o` from a file list |
| Switch between files and diff inside the popup | `Tab` / `Shift+Tab` |
| Switch between Commit and MRs | Click the page tabs or press `1` / `2` outside text inputs; `m` toggles pages |
| Filter MRs by target branch | `t` to choose, `x` to clear |
| Review the selected MR / PR diff | `Shift+D` from the list or request details |
| Go to an MR / PR | `g` searches by number, title, author or branch |
| Search MR / PR descriptions | `/` searches titles and descriptions |
| Preview MR / PR commit messages | `Tab` in request details, or click **Commits** |
| Switch between unified and side-by-side in the focused diff | `s` |
| Select diff lines / choose an agent target | `v`, then arrows / `p` |
| Add a comment to a diff selection | `c`, `Shift+Enter` for a new line, then `Enter` to choose an agent |
| Commit | `Ctrl+S` |
| Push | `Ctrl+P`, configurable |
| Refresh | `Ctrl+R` |
| Open the created MR / PR | Click its link, or focus it and press `Enter` |
| Return from inline diff / close a dialog or panel | `Esc` |

In the working-tree file list, `Space` stages an unstaged or untracked file and
unstages a staged file while keeping its working copy. To commit only staged files,
clear **Stage all changes** in the commit form. `d` opens a file-specific confirmation:
`y` discards both staged and unstaged changes to HEAD, or deletes a newly added
file; `n` or `Esc` cancels. Files changed after confirmation opens require a fresh
confirmation. Directory and submodule discards use their own Git workflow.

Outside text inputs, `j` / `k` move through rows and continue into the adjacent
focus area at a boundary. Entering a list or diff from above selects its first row;
entering from below selects its last. Tab jumps directly between areas while
retaining their positions. Active diff selections keep navigation inside the diff.

Selecting a file previews its diff inline. With commit history collapsed, the
preview fills the space below the compact file lists; expanded history shares
that space with the preview. Press `Enter` on a file or click the preview to read
it, and `Esc` to return to the file list. File clicks select without opening a popup.

### Review popup

Press `z` or `Shift+Enter` to open a popup covering 90% of the Herdr workspace
width and 88% of its height. Outside Herdr this opens a local dialog. Use `z` if
the terminal cannot report modified Enter keys.

The left pane groups changed files by directory for the working tree, branch
comparison, expanded commit or MR. Single-child folders share a row. File rows
show type markers or working-tree status, plus additions and deletions when
available and space permits. Staged and unstaged entries stay separate.

- Use `j` / `k`, arrows, or the mouse to choose a file. Click a directory to
  fold or expand it, or press `←` to collapse the parent and `→` to reopen it.
- Press `/` or click **Search files** to filter full paths. Space-separated
  terms match in any order. Use `↑` / `↓` to choose a match and `Enter` to read
  it. `Esc` in the tree clears the filter and restores the previous folds.

The right pane loads the diff on demand. Opening from the inline diff focuses
the right pane; other entry
points start on the left. `Tab` / `Shift+Tab` switch focus, and `Enter` on a file
focuses its diff. Below 54 columns, Tab switches between full-width panes.
The inline view keeps its own cursor, selection and folds. Press `Esc` to return.

Diffs open in `unified` mode by default. Set `"diff_mode": "side-by-side"` in
`config.json` to compare the old file on the left with the new file on the right.
The two columns scroll together. Within each change, deleted and added lines
pair in order, leaving the shorter side blank. Fold markers span both columns.

Press `s` in a focused diff to switch layouts while keeping your place and folds.
Finish a line selection with `v` or `Esc` first. This switch lasts for the current
view, including refreshes. Opening another file or popup uses the configured
default. For more room in a narrow panel, use `Shift+Enter` to open the popup.

Diffs show each change with **five unchanged lines before and after**, fixed
old/new line numbers, and folds for more distant context. Overlapping context
windows appear once. Use `↑` / `↓` to move, `←` / `→` to pan code horizontally, `PageUp` /
`PageDown` to move by a viewport, and `[` / `]` to jump between changes.
On a folded row, `Enter` expands 20 lines next to the change (`t` explicitly expands
from the beginning, `b` from the end), and `a` expands the whole
interval. Click the left/right half of a folded row to expand from the
beginning/end; Shift-click expands the whole
interval. Press `Space` on expanded context or its remaining fold to collapse that
interval again.

Context outside the patch loads in the background only when requested. If a working
file has changed since the diff opened, expansion asks you to press `r` to refresh.
Committed and staged context stays pinned to the version shown in the diff.
Refresh restores the selected source line when it still exists. Inserted/deleted
lines follow Herdr's theme, with bounded inline emphasis for edited portions of
paired lines.

Diffs use bundled [syntect](https://github.com/trishume/syntect) grammars from
[two-face](https://docs.rs/two-face/) and the active Herdr palette. No external
pager is required. Unknown languages, very long lines and content beyond the
[highlighting limits](docs/performance.md#folded-diff-viewer) keep regular diff
colors. Run `./bin/herdr-git-panel --syntax-licenses` for asset credits.

Drag with the left mouse button anywhere in the panel or diff popup to select
displayed text; releasing copies it without holding Shift. This copies the visible
characters, including line numbers and borders within the selection. Clicks activate
on release, and the mouse wheel still scrolls. The view stays fixed during a drag;
`Esc` cancels it and resizing clears it. Clipboard writes use OSC 52 through Herdr
to the hosting terminal (also over SSH), so that terminal must allow clipboard writes.
Selections above 192 KiB of UTF-8 text are rejected without changing the clipboard.

In local diffs and MR or PR reviews, press `v` and move with arrows or `j` / `k`
to select source lines for an agent. Shift-click can also extend the range when the terminal
forwards it. Press `p` to send the reference alone, or `c` to open **Comments**
for that range. The editor follows the cursor as you type, move or paste text.
Use `Shift+Enter` or `Alt+Enter` for a new line and `Enter` to choose an agent.
From the agent picker, `Esc` returns to the comment draft if you opened it with `c`.

The picker lists agents across the current Herdr server, including agents that
are working, blocked or starting. The bottom picker shows each agent's status
and follows Herdr's Space and tab order, nesting linked worktrees under their
primary Space when it is open. It selects an agent in the current Space if
there is one. Use arrows, `j` / `k` or page keys to move between agents. Press
`r` to refresh and keep the same pane selected if it is still listed.

Press `Enter` or **Send** in the picker to paste the reference, followed by a
blank line and your comment if you wrote one. A local reference looks like
`/absolute/path/to/file.rs:L12-L18`. An MR or PR reference links to the file and
lines at the diff's commit on GitLab or GitHub. Before pasting, the panel
verifies that the same agent still owns the foreground terminal and that
its input is ready. The picker sends no submit key. Multi-line drafts rely on
bracketed paste in the target terminal app. On success, the diff popup closes if
open and focus moves to the agent pane. The first and last selected
lines on the new side set the range. Deleted rows and fold markers are skipped
when finding the endpoints in a local diff. In an MR or PR review, a selection
containing only deleted lines uses the old side instead.
Review or edit the location there and press Enter to submit. Escape first cancels
the target picker or selection, then returns from the inline diff to the file list.

While selecting or choosing a target, the diff snapshot stays stable across file
updates. After an unconfirmed delivery, inspect the target's input and press `r`
in the picker to reload targets before retrying.

### MR and PR manager

Use the **1 Commit** and **2 MRs** tabs at the top, or press `1` / `2` outside
text inputs. Switching pages keeps the commit draft, MR selection and filters.
The icons beside the tabs show up to three requests from the current worktree's
branch in the same project: **● Open**, **✓ Merged**, **× Closed**.
If your terminal uses a recent Nerd Font, set `"nerd_font": true` in
`config.json` for pull request, merge and closed request icons in the header,
list and details. Leave it off if the icons appear as boxes.

![MRs page showing recent requests, their target branches and the selected open request !145](docs/mrs-preview.png)

The MRs page shows the 30 most recently updated requests by default. `Tab`
switches between the whole repository and the current **source** branch.
Press `t` or click **Target** to search local and fetched branch names, then use
arrows and `Enter` to apply. You can also type an exact branch name that has not
been fetched. Press `x` or choose **All branches** to clear it. GitHub and GitLab
apply the target filter before the 30-result limit. It works in either scope
and does not change the Git comparison or push destination.

- `j` / `k` or arrows move; `Enter` or a click opens the selected request.
- `g` opens **Go to MR / PR**. Fuzzy search by number, title, author or branch.
  Enter a positive number such as `42`, `!42` or `#42` to open that request even
  if it is outside the loaded lists.
- `/` searches the titles and descriptions of loaded requests from Recent,
  Branch and the current target filter. In both pickers, the match count updates
  above the bottom prompt. Choose a result with the arrows and press `Enter`,
  or click a result to open it.
- **Description** shows request metadata and the Markdown description. Press
  `Tab` or click **Commits** to load and preview commit messages as Markdown.
  Commit previews display up to 250 commits or 1 MiB of messages. Scroll with
  `j` / `k`, page keys or the mouse wheel. `Esc` returns one level.
- `r` in a list refreshes both the list and the branch summary, even with a
  target filter. In details it refreshes the active preview. `Ctrl+R` on the
  Commit page refreshes the branch summary.

Opening MRs checks the branch summary again if it failed or is at least a
minute old. A failed summary query retries once after five seconds. If a
filtered Branch view finds requests while the summary is empty or failed,
the panel rechecks the branch across all targets.

Press `Shift+D` from the list or details to review the selected request. Press
`s` to switch between unified and side-by-side diffs, or `Esc` to return to the
same request.

![Reviewing !145 with the changed file tree and a side-by-side diff of conversation.rs](docs/mr-review-preview.png)

MR and PR review reads a snapshot of the patches supplied by the forge. It never
checks out a branch or reads the local working copy for missing context. Use
`Tab` to switch panes. Use `v`, `c` and `p` on source lines in the patch to select
lines, write a comment, or send a reference to an agent. The reference uses a
commit permalink when available, or the request URL with the file, side and line
range when the forge cannot identify that revision. Reopen the review to get
updated patches. Binary, collapsed and omitted patches are labelled. Reviews
are limited to 3,000 files, 8 MiB of patches and 100,000 lines per file. The panel
reports an error if it cannot verify the file count.

The panel uses authenticated, read-only `gh api` or `glab api` requests. It
queries the branch in the background on opening, changing worktree, branch or
remote, and after creating an MR. There is no periodic polling. The selected
push remote takes precedence, then `default_remote`, then the first remote.
Configure self-hosted domains explicitly in [hosts](#self-hosted-github--gitlab).
Missing credentials or CLI errors leave local Git actions available.

### Codex thread titles in the agent sidebar

Codex can publish its thread title through its own terminal. Herdr receives that
title on the originating pane, so this works with Codex's shared daemon without
session-to-pane hooks, screen scraping, or a polling plugin.

In `~/.codex/config.toml`, add this setting to the existing `[tui]` table:

```toml
[tui]
terminal_title = ["thread-title"]
```

`thread-title` is the value saved by Codex 0.166.0's **Thread title** picker.
The footer's `status_line` is configured separately. In Herdr's `config.toml`,
set the Codex rows in the existing agent layout:

```toml
[ui.sidebar.agents.rows_by_agent]
codex = [
  ["state_icon", "terminal_title_stripped"],
  ["workspace", "tab"],
  ["agent"],
]
```

Run `herdr server reload-config` to apply the sidebar layout. New Codex terminals
use the saved title setting; in an already-running terminal, use `/title` and
select **Thread title** to apply it immediately. No shared-daemon or ChatGPT App
restart is needed. Unnamed threads use their thread ID until a title is generated.
Custom `$thread_title` reporting hooks can remain disabled with this layout.
See the [Codex `/title` documentation](https://learn.chatgpt.com/docs/developer-commands)
for the interactive title picker.

## Installation

Requires **Herdr ≥0.9.5**, Git, and macOS or Linux. Browsing or creating requests also requires an authenticated `gh` for GitHub or `glab` for GitLab.

### Install from GitHub

Requires **Rust ≥1.88** and Cargo:

```sh
herdr plugin install Zeppelinpp/herdr-git-panel
```

This installs the latest code from the repository's default branch. To update later:

```sh
herdr plugin update zeppelinpp.git-panel
```

Close and reopen an existing panel after updating.

To install a specific published version:

```sh
herdr plugin install Zeppelinpp/herdr-git-panel --ref v0.9.1
```

`plugin update` follows the installation's saved source/ref. A version pinned with
`--ref` stays on that ref; install the new tag explicitly to move to another release.

Add this shortcut to `~/.config/herdr/config.toml`:

```toml
[[keys.command]]
key = "cmd+shift+r"
type = "plugin_action"
command = "zeppelinpp.git-panel.toggle"
description = "Toggle Git panel"
```

Reload the config:

```sh
herdr server reload-config
```

If your terminal reserves `Cmd+Shift+R`, configure it to forward the shortcut or choose another key. On Linux, choose a shortcut your terminal transmits.

### Install a prebuilt release

Download the matching archive and `SHA256SUMS` from [the latest release](https://github.com/Zeppelinpp/herdr-git-panel/releases/latest). Rust is not required.

| Platform | Archive target |
| --- | --- |
| macOS Apple Silicon | `aarch64-apple-darwin` |
| macOS Intel | `x86_64-apple-darwin` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` |
| Linux x86_64 | `x86_64-unknown-linux-gnu` |

Linux archives require glibc ≥2.35, such as Ubuntu 22.04 or newer. For other Linux environments, install from source.

Verify the archive against `SHA256SUMS`, extract it to a permanent location, then run inside the extracted directory:

```sh
./bin/herdr-git-panel setup
```

Setup registers that directory, adds the shortcut and reloads Herdr config. Keep the directory in place. Release archives contain the latest published release; they may lag behind the default branch.

### Install a local checkout

```sh
git clone https://github.com/Zeppelinpp/herdr-git-panel.git
cd herdr-git-panel
sh scripts/build.sh
./bin/herdr-git-panel setup
```

For later local changes, rerun `sh scripts/build.sh`, then close and reopen the panel. No Herdr restart is needed. Locally linked installations are updated by rebuilding, rather than `herdr plugin update`.

## Configuration

Find the plugin's configuration directory:

```sh
herdr plugin config-dir zeppelinpp.git-panel
```

The default file is:

```text
~/.config/herdr/plugins/config/zeppelinpp.git-panel/config.json
```

Create or edit `config.json`, then close and reopen the panel. A complete example:

```json
{
  "direction": "right",
  "panel_ratio": 0.3,
  "diff_mode": "unified",
  "push_key": "ctrl+p",
  "history_limit": 150,
  "auto_refresh": true,
  "nerd_font": false,
  "default_remote": "origin",
  "hosts": {
    "git.kingdee.com": "gitlab",
    "github.company.example": "github"
  }
}
```

| Setting | Default | Description |
| --- | --- | --- |
| `direction` | `right` | Split direction relative to the invoking pane: `right` or `down`. Takes effect when the panel is reopened. Herdr does not currently support `left` or `up`. |
| `panel_ratio` | `0.3` | Fraction of the invoking pane's width (`right`) or height (`down`) assigned to the Git panel when it opens. Accepts `0.1` to `0.9` inclusive; use `0.5` for an even split. Applies to the toggle shortcut and worktree auto-open. |
| `diff_mode` | `unified` | Initial layout for inline and popup diffs: `unified` or `side-by-side`. |
| `push_key` | `ctrl+p` | Opens push confirmation. Use one key (a character, `space`, `enter` or a function key) with optional `ctrl`, `alt`, `shift` or `super` modifiers, e.g. `alt+f8`. Invalid bindings are ignored. |
| `history_limit` | `150` | Commits loaded initially and per “Load older commits” action. Must be greater than zero. |
| `auto_refresh` | `true` | Automatically refresh local changes. Set to `false` to refresh manually with `Ctrl+R`. |
| `nerd_font` | `false` | Use Nerd Fonts Octicons for MR and PR states. Requires a compatible terminal font. |
| `default_remote` | `origin` | MR / PR form fallback when the comparison has no push destination. |
| `hosts` | `{}` | Map self-hosted Git server hostnames to `gitlab` or `github`. |

### Self-hosted GitHub / GitLab

For a domain such as `git.kingdee.com`, set its platform explicitly in `hosts`. Use the hostname only, without `https://` or a repository path.

An `Unknown forge` message means the selected remote's hostname needs this mapping. Ensure the corresponding CLI is installed and authenticated against that server before retrying. Authentication stays with Git, `gh` and `glab`.

### Push destination

The comparison branch determines where the current branch is pushed:

| Selected comparison | Destination |
| --- | --- |
| `origin/release` | `origin`, branch `release` |
| Local `release`, tracking `upstream/stable` | `upstream`, branch `stable` |
| Local `release`, without an upstream | `origin`, branch `release`, if `origin` exists |

The confirmation shows the exact destination. Push does not force-update branches or change upstream settings.

### Theme and refresh

Colors follow Herdr's configured theme, including custom colors and accent. After changing the Herdr theme, press `Ctrl+R` or reopen the panel.

If automatic refresh is unavailable, the panel shows a message and manual refresh remains available. Network filesystems and very large Linux directory trees may need manual refresh. The panel never fetches remote branches; fetch through your normal Git workflow first.
