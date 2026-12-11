# Strider (Fellowship Files) — design

**Current implementation (reviewed November 29, 2026):** Strider is the shipped
file manager, replacing Nemo. Its original milestones below are a dated design
and test record. The 0.10.0 changes add expanded Create New/item/view/sort menus,
snapshot-checked safe Undo, and rubber-band selection with modifiers and edge
auto-scroll. See [CHANGELOG.md](../CHANGELOG.md) and `crates/fellowship-files/`
for the current behaviour; old “not built” notes apply to their stated milestone.

**Strider** (named by Chris, 2026-11-18; described as "File Manager") is a
file manager of FellowshipOS's own, with the feel and above all the
**behaviour of old (GNOME 2) Nautilus**. Decided by Chris on 2026-11-18.
Strider replaced Nemo in the desktop image on 2026-11-22, after Chris
toured it and approved it.

## Decisions (Chris, 2026-11-18)

| Question | Decision |
| --- | --- |
| Windows | **Browser by default** (back/forward, location bar, side pane). Old Nautilus's **spatial mode is an option** |
| Code | **Written fresh in Rust.** Old Nautilus's behaviour, layout and shortcuts are the specification; none of its GPL-2+ code is translated, so the licence stays ours |
| Toolkit | **iced**, like Settings: the shared themes, Chris's icon style and live theme switching come with it |
| File plumbing | Plain Rust for local files. **GIO** (called from Rust) for the trash, drives and network shares, the same plumbing Nemo uses |
| Where | `crates/fellowship-files` in fellowship-desktop, binary `fellowship-files`, app id `org.fellowship.Files` (both kept when it was named Strider, so shortcuts and folder opening keep working) |
| Name and icon | **Strider**, generic name "File Manager"; Chris's icon `assets/icons/apps/org.fellowship.Files.svg` (and a 256 px PNG), installed to `hicolor` as `org.fellowship.Files`. `tests/strider.sh` checks the launcher, dock, Alt+Tab and folder opening |

Caja (the maintained fork of GNOME 2 Nautilus) was offered and not chosen.

### Milestone 3 decisions (Chris, 2026-11-19)

| Question | Decision |
| --- | --- |
| Drives and shares | **GIO / GVfs**, as Nemo and the GTK dialogs use. The desktop image lists `gvfs-backends`, `gvfs-fuse`, `udisks2`, `polkitd`, `avahi-daemon` and `libnss-mdns` itself (the 1.0 image had none of the network pieces) |
| Saved share passwords | **Session only for now.** "Remember until you log out" works; "Remember forever" is shown greyed, waiting for the login keyring |
| Finding a FellowshipNAS | **The NAS advertises itself**: `fellowship-nas-smb` ships an Avahi service, `_fellowship-nas._tcp` (port 445, `admin-port=443`), and Strider lists those machines first under Network |

### Decisions after milestone 3 (Chris, 2026-11-19)

| Question | Decision |
| --- | --- |
| Bookmarks | **Read and write the standard GTK bookmarks file** (`~/.config/gtk-3.0/bookmarks`), so the file dialogs and Strider agree |
| Tabs | **In**: Ctrl+T opens a tab, as Nautilus 2.24 had them |
| Network drives | **Connect to a share and bookmark it** for easy access later; the bookmark lives in the same bookmarks file |
| Share passwords | Unchanged: remember for the session; "Remember forever" stays unavailable until the desktop keyring exists |
| Order of work | First the real SMB, USB and NAS discovery tests in a VM, and fixes for what they find. Then **search**, **Properties for drives and shares**, and **Extract Here / Compress…** |
| Deferred until Chris asks | Spatial mode, compact view, the Notes and Emblems panes |
| Nemo | ~~Stays in the image until Chris has toured Strider and approved the replacement~~ **Replaced 2026-11-22**: Chris toured Strider and approved it; Nemo left the package list (`fellowshipos` `0ffec27`) |

## The behaviour to match

This is old Nautilus as people used it in the GNOME 2.2x years, written down
as behaviour to implement, not as code to copy.

### The browser window, top to bottom

- **Menu bar**: File, Edit, View, Go, Bookmarks, Help. Every action is in a
  menu, with its shortcut shown beside it.
- **Toolbar**: Back, Forward, Up, Stop, Reload, then Home and Computer, then
  Search. Back and Forward also offer a dropdown of the places visited.
- **Location bar**: the **path bar** (one button per folder from the root
  or home down, scrolling arrows when it overflows), which turns into a
  **text field** with Ctrl+L, or as soon as you type `/` or `~`. On the
  right: the **zoom** control (−, the percentage, +) and **View as**
  (Icons, List, Compact).
- **Side pane** (F9 shows or hides it), with a chooser at its top:
  **Places** (Home, Desktop, File System, Network, Trash, then drives and
  bookmarks), **Tree**, **Information** (the folder's icon, name, item count
  and modified date), **History**, **Notes** (a note per folder), **Emblems**.
- **The view**: icons, list or compact (below).
- **Status bar**: `12 items, Free space: 40.2 GB`; with a selection,
  `"notes.txt" selected (2.3 KB)` or `3 items selected (1.2 MB)`.

### Views

- **Icons**: large icons with names under them, laid out in rows; a name
  wraps over up to three lines and is cut short with an ellipsis after.
  More details appear under the name as you zoom in (size, then date, then
  type), each chosen in Preferences. Arrange by name, size, type, date or
  emblems, reversed or not, or "Keep aligned".
- **List**: columns Name, Size, Type, Date Modified (more can be chosen);
  click a heading to sort, click again to reverse.
- **Compact**: small icons in columns, reading top to bottom.
- **Zoom**: 33 % to 400 % in steps; each folder remembers its own view, sort
  and zoom.
- **Type-ahead**: typing a name selects the first match, in any view.

### Opening and moving things

- **Double-click** opens (single-click is a Preferences choice). Folders open
  in the same window in browser mode.
- **Drag and drop**: within one disk a drag **moves**, between disks it
  **copies**. Ctrl forces a copy, Shift a move, Alt (or a middle-button
  drag) asks: Move here, Copy here, Link here, Cancel.
- **Copy, cut, paste** through Edit and the usual shortcuts; pasting into the
  same folder makes "(copy)" names.
- **A name already there**: a dialog shows both files (icon, size, date) and
  offers Replace, Skip, Rename, and for folders Merge, with "Apply to all".
- **Progress**: copies and moves report in a small File Operations window
  that can be cancelled; short ones never show it.
- **Delete** moves to the Trash. Shift+Delete deletes for good, after a
  confirmation. The Trash can restore an item to where it came from.
- **Terminal** (2026-11-24): right-click on empty space, a folder or a place has
  Open in Terminal; a text file has it too (an editor in a terminal), and a
  program or script marked to run has Run in Terminal.
- **Running a program file**: an executable text file asks Run in Terminal,
  Display, Run, or Cancel.

### Properties (Alt+Enter)

Tabs: **Basic** (name, type, size or item count, location, volume, modified,
accessed, free space), **Emblems**, **Permissions** (owner, group, and access
for owner, group and others; for folders also file access and "Apply
permissions to enclosed files"), **Open With** (the app list for this type,
with a default).

### Shortcuts

| Keys | Does |
| --- | --- |
| Ctrl+L | Type a location |
| Alt+Left / Alt+Right | Back / Forward |
| Alt+Up | Up to the parent |
| Alt+Home | Home |
| F5 or Ctrl+R | Reload |
| Ctrl+H | Show hidden files |
| Ctrl+1 / Ctrl+2 / Ctrl+3 | Icons / List / Compact |
| Ctrl++ / Ctrl+− / Ctrl+0 | Zoom in / out / normal |
| F2 | Rename |
| Delete / Shift+Delete | Move to Trash / delete for good |
| Ctrl+Shift+N | New folder |
| Alt+Enter | Properties |
| F9 | Side pane |
| Ctrl+D / Ctrl+B | Bookmark this folder / edit bookmarks |
| Ctrl+F | Search |
| Ctrl+W / Ctrl+Q | Close window / close all |

### Spatial mode (an option)

When chosen in Preferences: every folder opens in **its own window**, which
remembers its size, position, view, zoom and scroll. Opening a folder whose
window is already open raises that window. The window has no toolbar: a
button at the bottom left names the folder and lists its parents to open.
Ctrl+Up opens the parent; Shift with a double-click (or a middle-click)
opens a folder and closes the one you came from.

## How it fits Fellowship

- Colours, fonts and icons from the shared theme, switching live like
  Settings. Toolbar and pane icons in Chris's line style; file-type icons from
  the icon theme, as the launcher does.
- The desktop stays iconless (decided 2026-11-14): Files doesn't draw it.
- **Network** lists FellowshipOS NAS machines first; **Map a network drive**
  (on the roadmap) lives here.
- Engrampa's "Extract here" and "Compress…" become Files' own menu items.

## Milestones (proposed)

1. **Browse** — *built 2026-11-18* (`tests/files.sh`). The browser window: menus, toolbar, path bar and typed
   location, back/forward/up/home, icon and list views, sort and zoom,
   hidden files, the Places pane, the status bar, type-ahead, keyboard
   navigation, opening files in their apps, and the view following changes
   on disk.
2. **Move things** — *built 2026-11-18* (`tests/strider-ops.sh`). New
   folder, rename, copy/cut/paste, drag and drop, Trash (and restore),
   deleting for good, the File Operations panel, the name-conflict dialog,
   Properties: Basic, right-click menus, and **undo and redo** (below).
3. **Drives and network** — *built 2026-11-19* (`tests/strider-net.sh`).
   USB drives and disks (mount, eject), Computer, Network with FellowshipNAS
   machines first, Connect to Server, share passwords, Open With and the
   Permissions tab (below).
4. **Everyday gaps** — *built 2026-11-19* (`tests/strider-m4.sh`; shares
   and USB in VMs). Bookmarks (read and written), tabs, bookmarking a
   connected share, search, Properties for drives and shares, Extract Here
   and Compress… (below).
5. **Replace Nemo** — *done 2026-11-22*. Chris had toured Strider and
   approved it; Nemo left the desktop image's package list.

Deferred until Chris asks for them: spatial mode, compact view, the Tree,
History, Notes and Emblems panes.

## Where milestone 1 stands (2026-11-18)

Built: menus (unbuilt items greyed, saying which milestone brings them),
toolbar, path bar and typed location (Ctrl+L, or `/` and `~`), back, forward,
up (selecting the folder you came from) and home, icon and list views with
sorting and zoom remembered per folder, hidden files, the Places pane with
your folders and GTK bookmarks, the status bar's classic wording,
type-ahead, keyboard navigation, files opened with `gio open` (or
`xdg-open`), and the view following changes on disk (checked once a second).
File types and their descriptions come from shared-mime-info; icons from
the icon themes; toolbar icons are stand-ins drawn in Chris's line style
(`assets/icons/files/`), to be replaced as he draws them.

Known limits:

- In a **nested** session the compositor's window key is Alt, so Alt+arrows
  move the window instead of reaching Files; Backspace goes up there. On
  real hardware the window key is Super.
- Large folders: every item has a fixed height, so both views draw only the
  rows in sight (and one either side) and still know the folder's full
  height (2026-11-18). `tests/files.sh` opens a folder of 5,000 photos in
  about 0.3 s and jumps to the last with End.
- Folder item counts are counted in the background (2026-11-18), as old
  Nautilus did: the folder shows at once with "…" for each subfolder, and
  the counts fill in as they arrive, those in view first. Opening another
  folder stops the count. `tests/files.sh` holds each count back 2 ms
  (`FELLOWSHIP_FILES_COUNT_DELAY_MS`, a test-only stand-in for a slow disk):
  a folder of 2,000 folders shows within about 0.1 s while its counts take
  4.3 s.

## Milestone 2: moving things (2026-11-18)

- **Undo and redo** (Chris: "Ctrl+Z is my super power", so a must, though
  GNOME 2 Nautilus had none). Ctrl+Z, Shift+Ctrl+Z (or Ctrl+Y); the Edit
  menu names what it will undo ("Undo Move to Trash"). Every operation
  leaves a record of what it changed; reversing a record leaves the record
  that redoes it. Undoable: create folder, rename, copy (the copies go to the
  Trash), move, cut and paste, move to Trash (restored), restore (trashed
  again), links made by a drop. Not undoable, and the question says so:
  deleting for good and emptying the Trash. The last 50 steps are kept, per
  window.
- **The Trash** follows the freedesktop Trash specification directly
  (`trash.rs`), not through GIO as first planned: no GIO binding is
  available, and the spec is what GIO itself writes, so Strider, Nemo and the
  file dialogs still share one Trash. Items on another disk go to that disk's
  `.Trash-$UID`. The Trash view has old Nautilus's "Empty Trash" bar and
  Restore in its menus.
- **Copy, cut and paste** travel as Nautilus's own clipboard text
  (`x-special/nautilus-clipboard`, then `copy` or `cut`, then file URIs), so
  separate Strider windows (separate programs) paste each other's files.
  Because a Wayland clipboard lives in the program that copied, Strider also
  keeps the list in `$XDG_RUNTIME_DIR/strider-clipboard` for when the source
  window has closed. Pasting into the folder a file came from makes
  "name (copy)", "(another copy)", "(3rd copy)"…
- **Drag and drop** inside Strider: onto a folder, a place in the side pane,
  or empty space. Within one disk a drag moves, between disks it copies;
  Ctrl copies, Shift moves, Alt or a middle-button drag asks (Move Here,
  Copy Here, Link Here, Cancel). A label by the pointer says what a drop
  will do; the folder under it lights up.
- **Name already taken**: both items with size and date, Replace (the old
  one goes to the Trash), Skip, Rename (to a suggested free name, editable),
  Merge for folders, Cancel, and "Do this for every name that's taken".
- **File Operations**: copies and moves run on their own thread; anything
  still going after half a second shows in a panel with progress and
  Cancel, which removes a half-copied file.
- **Properties** (Alt+Enter): Basic tab, with a folder's contents counted in
  the background. Permissions and Open With were added in milestone 3.
- **Keyboard**: F2 rename, Delete trash, Shift+Delete delete for good
  (asks), Shift+Ctrl+N new folder, Shift+F10 or the Menu key for the
  right-click menu; in dialogs Enter takes the main answer, Escape cancels.

Known limits of milestone 2:

- Dragging **to and from other programs**, and between Strider windows, works
  (`crossdrag.rs`, on the window's own Wayland connection, since iced has no
  drag and drop between apps). Only copying is offered and asked for. Files on
  this computer only (no pictures dragged off web pages), and not by touch.
- The File Operations panel sits in the window rather than in a window of
  its own, as GNOME 2 had it.
- **Alt+drag** can't be checked in a nested session (Alt moves windows
  there); the middle-button drag that asks the same question is tested.
- `tests/strider-ops.sh` uses two test-only slowdowns,
  `FELLOWSHIP_FILES_COPY_DELAY_MS` and (in `tests/files.sh`)
  `FELLOWSHIP_FILES_COUNT_DELAY_MS`.

## Milestone 3: drives and the network (2026-11-19)

- **GIO on a thread of its own** (`gvfs.rs`). The window sends it commands
  and hears back events, so mounting a slow share never freezes the window.
  It watches GIO's volume monitor and sends the list of drives whenever one
  comes or goes.
- **Places that aren't folders** are named by URI and travel through
  history, the location bar and the title like folders: `computer:///`,
  `network:///`, `smb://nas.local/`. Typing `smb://…` in the location bar
  works. A share mounted through GVfs's FUSE bridge opens as an ordinary
  folder (`/run/user/…/gvfs/smb-share:server=nas.local,share=media`, titled
  "media on nas.local"), so copy, move, Trash and undo work on it unchanged;
  Up from a share goes to Network. Without `gvfs-fuse` a share is listed
  through GIO instead, and a bar says why files can't be changed there.
- **Side pane**: Places, then **Devices** (each drive, greyed until opened,
  with an Eject button) and **Network** (connected shares, with Disconnect,
  and Connect to Server…). Clicking a drive that isn't open mounts it.
  Ejecting the drive this window is in first steps out to Computer.
- **Computer** (toolbar, Go menu): File System, each drive, Network.
- **Network** (Places, Go menu): FellowshipNAS machines first, found over
  Avahi's D-Bus API (`nas.rs`), then everything GIO's network listing finds,
  with a NAS listed once even though it also appears as a Windows server.
  If GIO can't list the network, the NAS machines still show and a bar says
  why the rest can't.
- **Connect to Server** (File menu, side pane, right-click in Network): old
  Nautilus's form: service type (Public FTP, FTP with login, SSH, Windows
  share, WebDAV, Secure WebDAV, Custom Location), server, then optional
  port, share, folder, user and domain. It builds the location
  (`smb://HOME;chris@nas.local/Media/`) and opens it.
- **Questions a mount asks**: the password prompt (connect anonymously or as
  a user; username, domain, password; don't remember / remember until
  you log out / remember forever, greyed), and GIO's other questions (a
  server's unknown key, a drive that's busy) with their own choices.
  "Until you log out" keeps the password in `$XDG_RUNTIME_DIR/strider/`,
  a file only its owner can read in a folder emptied at logout. A password
  that stops working is forgotten and asked for again.
- **Open With**: the right-click menu says "Open with *default app*" (Enter),
  up to three other apps for the type, then "Open with Other Application…":
  every app with a filter, and "Remember this application for *type* files",
  which makes it the default in `mimeapps.list` (shared with every GTK app).
  Properties has an Open With tab to pick the default.
- **Permissions tab**, laid out as old Nautilus did: owner; access for the
  owner, the group and others in words ("Read and write", "Create and delete
  files"; "Special" for combinations with no name); the group, from the
  groups the person is in; "Allow executing file as program"; for folders,
  a File access level per class and "Apply Permissions to Enclosed Files";
  last changed. Changes apply at once and each is **undoable**, including
  applying to everything inside a folder (one Ctrl+Z). Someone who isn't the
  owner sees the settings in words with the reason they can't change them.
- **Checked in VMs (2026-11-19)**, below. Still not built: "Remember
  forever" for passwords (waits for the login keyring).

`tests/strider-net.sh` runs eight steps in a nested session: Computer;
Network finding a test NAS advert (published on the loopback interface
only, so it never reaches the network); opening it; Connect to Server; the
password prompt; Open With with "remember"; the execute checkbox and an
access level, undone and redone on disk; and a folder applying its
permissions to what's inside, undone in one step.

### Checked against a real NAS and a USB stick (2026-11-19)

`desktop/tests/vm-strider.py` in fellowshipos boots the desktop image
and an installed FellowshipNAS in two VMs on a private network segment
(QEMU's socket multicast on 127.0.0.1, so nothing reaches the real
network). The NAS has a mirrored pool, a user and an SMB share; the
desktop image now carries GVfs's backends, its FUSE bridge, Avahi and
polkit. Seen working there:

- **Network** lists the NAS by its `_fellowship-nas._tcp` advert, and
  `nas-verify.local` resolves over mDNS.
- **The NAS** asks for a password (the real prompt, from the server),
  then lists its shares; **a share** opens through the FUSE bridge as an
  ordinary folder ("docs on nas-verify.local") and appears in the side
  pane with Disconnect.
- **Copying onto the share** works; **undo** asks first, because a share
  has no Trash (below).
- **"Remember until you log out"** keeps the password in
  `$XDG_RUNTIME_DIR/strider/passwords.json` (mode 0600) and a later mount
  used it without asking.
- **Bookmarking** the share (Ctrl+D) writes `smb://…/docs/` to the GTK
  file; after **Disconnect**, the bookmark connects it again.
- **Properties** of the share (Windows share, address, `cifs`, space used
  and free from the NAS) and of the **USB stick** (removable drive,
  `/dev/sda`, ext4, space).
- **The USB stick** appears under Devices when plugged in, mounts when
  clicked, and **Eject** unmounts it and steps the window out to Computer.

What the VMs found, all fixed:

| Found | Fix |
| --- | --- |
| Opening Network waited for GVfs's own network listing, which on a network with nothing answering Windows browsing never comes | Network shows FellowshipNAS machines at once, says it's looking for others, and after 12 s says none answered |
| The GIO thread checked a place's FUSE folder with an ordinary `stat`; for a backend that doesn't answer, that blocked the thread and every later request | GIO's own asynchronous answer says what a place is; nothing on that thread touches FUSE paths |
| After a share mounted, nothing more came back | GVfs finishes some work on GLib's default main context, which nothing ran; the GIO thread now runs that context |
| …which let GIO's default "unhandled" reply answer every password prompt before the person could ("Invalid argument") | Strider's handlers stop GIO's default ones, as GTK's dialogs do |
| A prompt stayed up after its mount had failed | A failed mount closes its questions |
| Copying onto a share failed: GVfs's FUSE bridge can't `chmod` | A copy that can't keep Unix permissions is still whole, as in Nautilus |
| Moving to the Trash and undoing a copy on a share failed: a share has no Trash | Both ask first: "can't go to the Trash; delete permanently?", saying it can't be undone (or redone) |
| A USB stick wouldn't open: "not authorized" | The image lacked polkit's daemon; `polkitd` is in the desktop package list |
| Bookmarks sat below Connect to Server, out of sight | They sit under Places, as old Nautilus had them |

Also found, not Strider's: the NAS's Samba only allows its LAN subnet
(`fnas lan set`), and the test setup has to set it to the test segment.
The 1.0 desktop image had none of GVfs's network backends, FUSE bridge or
Avahi: Nemo didn't pull them in, and `build.sh` lost the desktop package
between images when building NAS and desktop together.

## Milestone 4: everyday gaps (2026-11-19)

Chris's order after milestone 3. `tests/strider-m4.sh` runs them in a
nested session.

- **Bookmarks** (`bookmarks.rs`): the GTK bookmarks file is read and
  written, so the file dialogs, Nemo and Strider agree. Ctrl+D bookmarks
  the place shown (a share by its `smb://` address, never its FUSE
  folder); Ctrl+B is old Nautilus's Edit Bookmarks: the list, the chosen
  one's name and location, Up, Down and Remove. Every change is saved at
  once and undoable; a change made by another program meanwhile isn't
  overwritten by an undo. Bookmarks show under Places and in the
  Bookmarks menu; a share's bookmark connects it, asking for the password
  if it isn't remembered.
- **Network drives**: Connect to Server has old Nautilus's "Add bookmark"
  and "Bookmark name"; the bookmark is added once the share has opened, so
  a typo doesn't leave one that goes nowhere.
- **Tabs** (`tabs.rs`): Ctrl+T opens the place shown in a new tab, Ctrl+W
  closes a tab (the window with its last), Ctrl+Page Up and Page Down step
  through them, Alt+1…9 jumps, and a folder's right-click menu has Open in
  New Tab and Open in New Window. The tab bar appears once there are two;
  a middle click closes a tab. Tabs behind keep their place, history,
  selection and scroll, and are read again when brought forward.
- **Search** (`search.rs`): Ctrl+F, Go ▸ Search for Files… or the toolbar
  put a search field where the location bar was. Enter looks through the
  folder shown and everything below it for names holding every word typed;
  results stream in, with a Location column, and are ordinary files. It
  skips hidden folders unless hidden files are shown, doesn't follow links
  to folders, stays out of `/proc`, `/sys`, `/dev` and shares (unless it
  started in one), and stops at 5,000. Escape, Back or Done ends it; Stop
  stops it.
  - **With the file index** (fellowship-desktop's `docs/file-index-plan.md`,
    M3, 2026-12-11): results come as you type, after a 150 ms pause, from
    `org.fellowship.Index1` on the session bus. Its answer names the folders
    it doesn't cover (left out, hidden, other drives and shares, changes it
    hasn't caught up with), and those are walked as before, so nothing is
    missed; each result is checked on disk first. With no index, or none
    answering within 3 s, it is the walk alone, on Enter.
  - **Sort and filter** (Chris, 2026-12-11): a button on the search bar,
    View ▸ Search Sort and Filters or Shift+Ctrl+F show a row under the
    field: best match first or the columns' order, and type, modified and
    size filters; Taken, Artist and Author are there, waiting for file
    details. Off until turned on, and remembered (`search_filters` in
    `files.json`). Off, no filter applies.
- **Properties for drives and shares** (`placeprops.rs`): from a drive or
  share's right-click in the side pane, or Properties on one in Computer or
  Network: type, location or address, device, file system, and a bar of
  space used, free and total, with Open and Eject or Disconnect.
- **Extract Here and Compress…** (`archive.rs`), Strider's own rather than
  Engrampa's: the image's archivers do the work (`tar`, `7z`, `zip`).
  Extract Here unpacks beside the archive through a hidden folder, keeping
  one top-level item as it is or putting several in a folder named after
  the archive, never overwriting. Compress… asks the name and kind (.zip,
  .tar.xz, .tar.gz, .7z). Both show progress, can be cancelled, and undo
  moves what they made to the Trash.
- **Stop** (toolbar, View menu, Escape) now stops a place GIO hasn't
  answered for, or a search.

## Thumbnails (2026-11-18)

Pictures (JPEG, PNG, WebP, GIF, BMP, TIFF, TGA) show themselves in the icon
view.

- **Only what's in sight.** After every change to the view, Files asks for
  thumbnails of the pictures drawn now; the queue is replaced, not added to,
  so scrolling past a thousand photos doesn't leave a thousand jobs behind.
  A few worker threads (half the cores, at most four) make them; nothing heavy
  runs on the window's thread.
- **The shared cache.** Thumbnails are kept in the freedesktop thumbnail
  cache (`$XDG_CACHE_HOME/thumbnails/normal`, 128 px, or `large`, 256 px,
  above 128 px icons), named by the MD5 of the picture's URI and stamped with
  `Thumb::URI` and `Thumb::MTime`, so other file managers and file dialogs
  share them. Files are written owner-only and swapped into place whole.
  In memory, the newest 900 are kept.
- **Never stale.** A cached thumbnail is used only when its `Thumb::MTime`
  matches the picture. Pictures in sight are checked once a second, so a
  picture edited in place (which doesn't change its folder) gets a new
  thumbnail within about a second.
- **Until it's ready**, or if the picture can't be read (or is over 64 MB),
  the file keeps its type icon. Folders stay the gold Fellowship folder.
- **Measured** (`tests/files.sh` step 9, 5,000 camera-sized 3000×2000 JPEGs,
  Page Down 40 times 60 ms apart): on the first visit, nothing cached, the
  slowest key waited 16 ms (median 5 ms) while 887 thumbnails were made
  behind it; cached, 8 ms. Building the view never took more than 1.6 ms.

## Chris's answers (2026-11-18)

- **Toolbar icons**: keep the matching gold line icons in
  `assets/icons/files/`, **gold in every theme** like the folders and the
  dock's tree (unavailable buttons stay greyed).
  (Changed 2026-11-20: in light mode the toolbar icons use a darker gold,
  `#8A6A2C`, in all four themes. `#D4AE5D` measured 1.87–1.99:1 on the light
  toolbars; the darker one is 4.48–4.76:1, and 3.35:1 or more on a hovered
  button. Dark mode keeps `#D4AE5D`; the folders keep it in both modes.)
- **Folders**: one Fellowship folder design throughout (views, path bar,
  Places), in `assets/icons/files/folder.svg`, **gold in every theme**,
  like the tree on the dock. Files keep the icon theme's type icons; Trash keeps its trash can.
- **Bookmarks**: Ctrl+D and the Bookmarks menu say "Bookmarks aren't
  available yet"; the GTK bookmarks file is read, never written.
  (Superseded 2026-11-19: the file is read and written.)
- **Thumbnails**: built 2026-11-18 (below). **Tabs**: still left for a
  later walkthrough. (Decided 2026-11-19: in, with Ctrl+T.)
- **Alt+Up** in a nested session belongs to the compositor; Backspace goes up
  there, and that's enough for testing.

## Open questions for Chris

None open. Bookmarks, tabs, thumbnails, network drives and passwords were
decided (above); the toolbar and pane icons are Chris's gold line icons in
`assets/icons/files/`.
