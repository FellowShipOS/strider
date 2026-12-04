# Strider

**Federated architecture (Desktop 0.14.0+):** Strider is independent and no longer edited under `fellowship-desktop/crates/fellowship-files`. Desktop owns packaging and integration tests; fellowship-libs owns shared crates. See the [repository ownership map](https://github.com/slackerchris/fellowship-libs/blob/main/ARCHITECTURE.md) and [agent guidance](AGENTS.md).

The FellowshipOS file manager: old (GNOME 2) Nautilus's way of working,
rebuilt in Rust with iced. A browser window by default, spatial windows as an
option, the freedesktop Trash and thumbnails, Open With, network places
through GIO, and dragging files to and from other programs.

The design and its milestones are in [docs/files-design.md](docs/files-design.md).

## Building

```sh
cargo build --locked --release
cargo test --locked
```

The program is `fellowship-files` and its app ID `org.fellowship.Files`
(`crates/fellowship-files/data/org.fellowship.Files.desktop`). Needed to
build: Rust (stable), GLib's and Wayland's development files.

Shared code comes from
[fellowship-libs](https://github.com/slackerchris/fellowship-libs): the
desktop's theme and icon lookup, its compositor's messages, natural name
order, the Trash, thumbnails, Open With, and the note it leaves for
[Westlight](https://github.com/slackerchris/westlight).

FellowshipOS Desktop ships it as the `strider` package, built from a tag of
this repository.
