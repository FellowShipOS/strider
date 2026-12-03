# Repository guidance

**Strider** is the FellowshipOS file manager (`fellowship-files`). It moved
here from fellowship-desktop on 2026-12-02 with its history; the plan is
fellowship-desktop's `docs/repo-split-plan.md`, phase 4. Its design and
progress are [docs/files-design.md](docs/files-design.md).

- This repository builds and tests on its own. Never make a build, test or CI
  step here need a fellowship-desktop checkout.
- Shared code comes from fellowship-libs, pinned by tag. A change there is
  made there, tagged, and then the pin moves here.
- The program name `fellowship-files` and the app ID `org.fellowship.Files`
  stay as they are: the desktop's default apps, dock and Open With use them.
- The nested-session tests (`tests/strider*.sh`, `files.sh` and others) and
  the VM tests stay in fellowship-desktop, since they need the desktop. They
  build Strider from `FELLOWSHIP_STRIDER_SRC` (default `external/strider`
  there). Run them before tagging a release the desktop will ship.
- The icons in `assets/icons/files/` are also kept in fellowship-desktop,
  whose Fellowship icon family is drawn from `folder.svg`: a redrawn icon is
  changed in both repositories.
- `main` is the one long-lived branch. One commit, one area, with the area as
  the subject's prefix (`files:`, `docs:`).

## Releases

- Strider's version is in `crates/fellowship-files/Cargo.toml`, recorded in
  CHANGELOG.md, tagged `vX.Y.Z` on `main`. Tags are never moved or deleted.
- `Cargo.lock` is committed, and builds use `--locked`.
- FellowshipOS Desktop builds the tag in its `image/strider/PIN`, checks it is
  that commit, ships it as the `strider` package (which `fellowship-desktop`
  depends on), and can publish a new Strider without a desktop release.

Bring new features and policy changes to Chris before starting them.
