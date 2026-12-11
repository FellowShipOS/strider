# Changelog

Strider keeps its own version, apart from FellowshipOS Desktop's.

## 0.6.0 (2026-12-11)

- **Search uses the file index** when `fellowship-indexd` is running:
  results come as you type, and folders the index doesn't cover are still
  looked through, so nothing is missed. Without it, search is as before.
- **Sort and filter** for search: best match first, and filters for type,
  date modified and size. Off until turned on with the button on the search
  bar, View ▸ Search Sort and Filters or Shift+Ctrl+F.
- **Search no longer goes into network shares mounted below where it
  started**, such as NFS shares in `~/Network`, so a share that stopped
  answering can't hold it up. A share's own folder is still found by name.

## 0.5.1 (2026-12-11)

- **Connect to Server shows only the fields the chosen type uses**: domain
  for Windows shares, the version for NFS, HTTPS for WebDAV, and no user name
  for NFS. Fields that didn't apply used to stay, grayed out.
- Windows shares no longer ask for a port; they use the standard one, 445.

## 0.5.0 (2026-12-11)

- **One Connect to Server for every kind of share**: Windows share, NFS, SSH,
  FTP and WebDAV ask the same things — server, remote folder, the folder here
  it shows in (Mount at, with Browse…) and user name — with what a kind
  doesn't use grayed out and why. Each shows in `~/Network/NAME` unless
  another folder is chosen; disconnecting or logging out clears it. Custom
  Location is gone: the location bar (Ctrl+L) takes a full address. Public
  FTP is FTP with no user name.
- **NFS**: versions 4 and 3 (or Automatic). Linux mounts it, through a small
  root helper (`strider-nfs-helper`) that takes only NFS, only at
  `/media/you/NAME` or an empty folder of your own, always `nosuid,nodev`.
  Whoever is signed in at the computer needs no password; anyone else needs
  an administrator's. `nfs://` addresses work in the location bar and as
  bookmarks. Packages need `nfs-common` and `pkexec`.
- **Connect to Server says why it failed**: a wrong folder, share or server
  brings the dialog back as it was filled in, with the reason in it. It used
  to close at once and leave the reason in the status bar for five seconds.

## 0.4.0 (2026-12-07)

- **Open With shows an app's chosen icon** (FellowshipOS Desktop RC1 G2):
  an icon chosen for an app in Settings → Icons → App icons comes first,
  through `open-with`. The list of apps is read again when the desktop's
  look changes, so a new choice shows without pressing F5.
- Pinned `fellowship-libs` `v0.9.0`.

## 0.3.0 (2026-12-07)

- **The normal zoom follows Settings → Icons → Sizes** (FellowshipOS Desktop
  RC1 G1): a folder with no zoom of its own opens at 66 %, 100 % or 150 %
  (`files =` in `~/.config/fellowship/icons`) and changes as soon as the
  setting does. The zoom button and Ctrl+0 go back to it. A folder's own zoom
  is now kept as `zoom_step` and only when it differs from the normal one;
  the old `zoom` key is still read, its step 3 meaning "the normal zoom".
- Pinned `fellowship-libs` `v0.8.0`.

## 0.2.0 (2026-12-04)

- **Shared focus, text editing menus & keyboard menus** (`5eb6bf3`): pinned
  `fellowship-libs` `v0.6.0` and adopted `fellowship-focus` across editable
  fields, dialogs, menubar menus, and context menus (right-click &
  `Menu`/`Shift+F10` edit menu, per-field Undo/Redo, middle-click primary
  paste, visible keyboard focus, and `Tab`/`Shift+Tab`/arrow menu stepping).
- **Folder merge & conflict safety** (`c4ce2cc`): choosing *Merge* with *Apply
  to all* now auto-merges folders only and still prompts on conflicting files
  inside them instead of silently deleting them; replacing a file during a
  merge moves the existing file to Trash (matching top-level Replace);
  folder-over-file collisions inside a merge prompt instead of failing with
  `ENOTDIR`.
- **Reliable recursive copy & cross-disk move progress** (`c4ce2cc`):
  `copy_tree` now reports `read_dir` I/O errors instead of treating unreadable
  directories as empty, and cross-disk moves track byte progress instead of
  mixing item counts with bytes.
- **Live ISO drag-and-drop, GVfs responsiveness & Shift-arrow selection**
  (`c4e0619`): `same_disk` now checks the source's parent folder device ID so
  lower-layer overlayfs files move instead of copying; the 1 s directory/image
  poll skips GVfs FUSE mounts so a vanished share does not freeze the UI
  thread; `Shift+Arrow`/`Home`/`End`/`PageUp`/`PageDown` now extend selection.
- **Encrypted-volume prompt, per-disk Empty Trash & thumbnails** (`6aeba49`):
  encrypted-volume unlock prompts default to not caching passphrases in
  plaintext, use *"Unlock drive"* / *"Unlock"* wording, and clean up mount
  operations on error; *Empty Trash* empties the viewed `.Trash-$UID/files`
  folder when open; removed unsupported `image/x-tga` from `thumbnailable()`.

## 0.1.0 (2026-12-02)

- Moved from fellowship-desktop into its own repository, with its history,
  its icons (`assets/icons/files`) and its design document. It takes all its
  shared code from fellowship-libs v0.4.0 and nothing from the desktop.
- About names the FellowshipOS release from os-release, and no FellowshipOS
  release on another system.
- First packaged release: FellowshipOS Desktop ships it as the `strider`
  package, which the desktop depends on.
