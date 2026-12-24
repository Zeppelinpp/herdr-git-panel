# Changelog

## [0.9.1] - 2026-12-25

### Added

- In a GitHub PR or GitLab MR, press `Shift+D` to open the diff. Use `v` to select lines, `c` to write a comment, or `p` to send the reference alone to an agent.
- Remote references link to the file and line range at the diff's commit whenever the forge supplies enough information. A selection containing only deletions uses the old revision. If a revision cannot be determined, the reference includes the request URL, file, side and line range.

## [0.9.0] - 2026-12-24

### Added

- Open an MR or PR to preview its description as Markdown. Switch to **Commits** to preview the commit messages.
- Use `g` for fuzzy search by request number, title, author or branch. An exact number can still open a request outside the loaded lists. Use `/` to search loaded titles and descriptions, with matching excerpts and a live match count.
- Select code in a local diff and press `c` to write a comment. Use `Shift+Enter` for a new line, then `Enter` to choose an agent. The paste includes the file and line reference followed by the comment. `Esc` from the picker returns to the draft.

### Changed

- The agent picker lists all reported agents across Spaces, shows status with a glyph and text, and keeps linked worktrees grouped under their primary Space. It checks the target and its input before pasting.
- Use Herdr’s paste handling to deliver the reference and any comment without sending a submit key.

## [0.8.1] - 2026-12-17

### Added

- Press `p` in either diff view to paste a file path and line range into a ready agent in any Space on the current Herdr server. The picker groups agents by Space, nests linked worktrees under their primary Space and selects a local agent first when available.
- Set `"nerd_font": true` in `config.json` to use Nerd Font icons for MR and PR status in the header, list and details.

### Fixed

- Refresh stale or missing branch summaries when opening MRs. Pressing `r` in a filtered list now refreshes the summary across all targets, and failed summary queries retry once after five seconds.

## [0.8.0] - 2026-12-16

### Added

- Open the file browser and diff together with `z` or `Shift+Enter`. Press `Tab` to move between them.
- Browse a compact directory tree with file-type markers and line counts. Press `/` to filter paths or click a folder to fold it.
- Highlight source code with the active theme in inline and popup diffs.
- Switch between Commit and MRs with `1` / `2`. Browse requests by source and target branch, press `Enter` for details or `g` to go to a number.
- Press `Shift+D` on a request to review the GitLab or GitHub patches without checking out the branch.
- Compare old and new code side by side in inline and popup diffs. Press `s` to switch layouts, or set `diff_mode` to `side-by-side` in `config.json`. The default is `unified`.

### Fixed

- Keep the current focus and explain why Commit or Push is unavailable when invoked by shortcut. Recheck pending actions after a background refresh.
- Ignore malformed Push shortcuts and prevent modified keys such as `Ctrl+P` from activating plain-letter commands in the diff popup.
- Show only review popup shortcuts that apply to the current focus, including in short panels.
- Review MRs on older GitLab servers that return HTTP 404 for `/diffs` by using `/changes` and checking the file count and overflow flag. Forge errors now report HTTP status when available.

## [0.7.8] - 2026-12-01

### Changed

- Open the Git panel at 30% of the pane it splits by default. Set `panel_ratio` to change the share or use `0.5` to keep an even split.

## [0.7.7] - 2026-12-01

### Fixed

- Paste selected diff line ranges into agents from the diff popup. After pasting from either diff view, focus the agent pane and close the popup if it is open. If focusing fails, report that the text was pasted and leave the diff open.

## [0.7.6] - 2026-11-18

### Changed

- Press `p` on a diff selection to paste its absolute file path and new-side line range into the chosen agent's input, for example `/repo/src/main.rs:L12-L18`.

### Fixed

- Place the cursor at the end of prefilled inputs, including PR and MR branch fields.
- Keep the cursor and text visible when editing inputs containing wide characters.

### Documentation

- Explain how to display Codex thread titles in the Herdr agent sidebar.

## [0.7.5] - 2026-11-06

### Added

- Drag with the left mouse button to copy visible text from the panel or diff popup on release, without holding Shift. Selection handles Unicode and multiple lines, keeps the displayed snapshot stable, and uses OSC 52 to reach the hosting terminal's clipboard, including over SSH.
- Open the Git panel automatically when creating or opening a worktree workspace, without taking focus.

### Changed

- Activate clicked controls on mouse release so dragging from a button, branch or commit does not trigger it. Use `v` and keyboard navigation to select source lines for `p` agent delivery; Shift-click remains available when forwarded by the terminal.

### Fixed

- Follow the sibling terminal's current repository and worktree while preserving separate commit drafts and rejecting stale updates.
- Tighten spacing between commit metadata and expanded file rows in the history graph.

## [0.7.4] - 2026-10-29

### Added

- Show the commit message, author and date (`YYYY-MM-DD | HH:mm`) in compact two-line history entries.
- Add a full-panel README preview.

### Changed

- Default branch comparisons to the current local branch and rename the request action to **Create PR/MR**.
- Render branch and merge relationships with rounded graph connectors and remove extra connector spacing between commits.

## [0.7.3] - 2026-10-28

### Added

- Press `Shift+Enter` in an inline diff to open a larger popup covering 90% of the Herdr workspace width and 88% of its height. Working-tree, branch and history diffs share the existing viewer controls, including `v`, `p`, `Enter` and `a`.
- Enable terminal keyboard disambiguation for modified Enter keys. Use `b` to expand folded context from the bottom in the inline view.
- Configure the Git panel split direction as `right` or `down`.

### Behavior

- Open the popup from the current preview source while preserving the inline view's cursor, selection and folds. The popup reads its own current diff snapshot.

## [0.7.1] - 2026-10-28

### Added

- Press Space in the working-tree list to stage or unstage the selected file while preserving its working copy.
- Press `d` to discard all changes to the selected file, with a file-specific `y`/`n` confirmation and protection against edits made while the dialog is open.
- Move across file lists, inline diffs, history and other non-editing focus areas with `j`/`k` at row boundaries. Tab remains a direct focus jump; active diff selections stay inside the diff.

### Performance and fixes

- Keep file actions on the serialized background Git worker and refresh only working-tree data afterward. Preserve drafts, cached history and the user's current selection.
- Preserve path identity for queued file actions and prevent hidden or clipped discard confirmations from accepting destructive input.

## [0.7.0] - 2026-10-28

### Features

- Preview the selected file inline below the compact file lists. Collapsed commit history gives the preview the available space; expanded history shares it. Enter focuses the diff, Esc returns to files, and `o` opens a popup.
- Show five context lines around each change, with fixed old/new line numbers, bounded inline emphasis, and expandable unchanged intervals. Missing context loads on demand against the displayed file version.
- Select diff lines with `v`, mouse drag or Shift-click, then press `p` to choose a ready Herdr agent pane in the current workspace. Paste repository, file, comparison and line-numbered source into its input for submission there.

### Performance and fixes

- Render only viewport rows, coalesce fast file selection for 75ms, discard stale reads, and preserve loaded context and reading position across same-content refreshes.
- Preserve file mode and missing-final-newline information; handle Unicode, Tab stops and scroll positions beyond 65,535 lines.
- Keep review selections stable during repository refreshes, revalidate agent targets before delivery, and disable delivery when its picker is hidden or too small.

## [0.6.0] - 2026-10-27

### Fixed

- Lowercase the plugin id to `zeppelinpp.git-panel`. Herdr percent-encodes uppercase letters when it derives the plugin config directory, so `Zeppelinpp.git-panel` produced `plugins/config/%5Aeppelinpp.git-panel` while the documented path and the plugin's own fallback pointed at the unescaped directory. The lowercase id keeps the config directory, the documented path and the manual-run fallback identical.

### Breaking

- Existing 0.5.0 installations must relink or reinstall: the id, config directory and keybinding command change again. Move settings from `plugins/config/%5Aeppelinpp.git-panel/config.json` to `plugins/config/zeppelinpp.git-panel/config.json`, and set the binding command to `zeppelinpp.git-panel.toggle`.

## [0.5.0] - 2026-10-27

### Breaking

- Rename the plugin id from `kingdee.git-panel` to `Zeppelinpp.git-panel` to match the publishing repository. Existing installations must relink or reinstall, because the registry id, managed plugin path, config directory and keybinding command all derive from the id.

### Upgrade

- Set the keybinding command to `Zeppelinpp.git-panel.toggle` in `~/.config/herdr/config.toml`, and move any settings from `plugins/config/kingdee.git-panel/config.json` to `plugins/config/Zeppelinpp.git-panel/config.json`.

## [0.4.2] - 2026-10-26

First published release of Git Panel for Herdr.

### Features

- Native Rust sidebar toggled with Cmd+Shift+R and file diffs in Herdr popups.
- Search local branches and already fetched remote references without automatically fetching.
- Separate working-tree and committed-branch stats, including staged, unstaged and untracked files.
- Commit title/description fields, GitHub PR and GitLab MR creation through gh/glab, and clickable MR links.
- Push to the selected comparison branch with an explicit destination confirmation.
- Orca-inspired colored commit rails, inline file stats, Unicode-aware labels and inherited Herdr themes.
- On-demand rendering and cached lists, with no idle redraw timer.

### Fixes

- Skip unavailable controls and empty lists in Tab/Shift+Tab navigation.
- Start history collapsed at the bottom so working-tree changes get more space.
- Use a visible, theme-accent insertion cursor in focused inputs.
- Focus history rows immediately after expansion so j/k navigation continues through commits and files.

### Distribution

- Source installation through `herdr plugin install Zeppelinpp/herdr-git-panel --ref v0.4.2`.
- Prebuilt macOS and Linux packages for ARM64 and x86_64, with SHA-256 checksums.
- Automated validation and tag-triggered GitHub Releases.
