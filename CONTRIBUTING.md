# Contributing

## Local tooling

Tasks and architecture both live as Markdown in this repository. Both tools run
locally, need no account, and talk to no external service.

### backlog.md — tasks

```bash
npm install -g backlog.md
```

Tasks are the files under `backlog/tasks/`. Read and change them through the
CLI rather than by hand, so field types and metadata stay consistent:

```bash
backlog task list --plain          # the board
backlog task view TASK-001         # one task, with its acceptance criteria
backlog board                      # kanban view
```

Agent instructions are in [AGENTS.md](AGENTS.md), written by `backlog init`.

### groma.md — architecture map

```bash
npm install -g groma.md
groma view                         # terminal map
groma web                          # browser map
```

The map is the Markdown under `groma/`, stored as an
[Open Knowledge Format 0.2](https://github.com/GoogleCloudPlatform/open-knowledge-format/blob/main/SPEC.md)
bundle: one document per element. Change it only through the `groma` CLI, never
by editing those files. Run `groma agent-instructions` for the guide covering
the job you are doing.

`groma scan` folds source evidence into the map, which needs the two official
scanners. `groma/config.json` deliberately records **no** scanner, because a
scanner entry pins an install location and a clone on another machine would
carry a path that does not exist there. Install them once per machine:

```bash
groma plugin add @groma/scanner-rust
groma plugin add @groma/scanner-python
groma plugin list                  # confirm both say "found"
```

A scan supplies evidence and initial placement; it does not settle the
architecture. The descriptions and relationships are curated.

### Note for the herdr pod

Both tools ship Bun-compiled, glibc-linked binaries, and the herdr pod has no
ELF interpreter at `/lib64/ld-linux-x86-64.so.2`. The wrappers in
`~/.local/bin/{backlog,groma}` invoke them through the glibc loader in the nix
store; `groma` additionally needs `libstdc++.so.6` on `LD_LIBRARY_PATH`.

Two consequences there, neither of which affects an ordinary machine:

- `groma plugin add <npm-package>` fails. It re-execs itself as `bun pm`, which
  the explicit loader cannot follow. Install the package with `npm` into a
  directory and `groma plugin add <that-path>` instead.
- `groma scan` cannot run the Rust scanner. The scanner is a separate spawned
  binary, so it does not go through the wrapper, and `posix_spawn` fails with a
  misleading `ENOENT` — the file is present, the interpreter is not. The Rust
  side of the map is curated rather than scanned there.

## Checks before a pull request

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd trackers/mediapipe-py && uv run ruff check && uv run pytest
```

After a change to the tracker's code for cameras, also run its test at a computer with a webcam:
`cargo test -p handos-tracker --test camera -- --ignored`.

A change that users notice also changes the user documentation in `website/`.
`website/STYLE.md` says how its pages are written. The API reference there is
made from `runtime/types/handos.d.luau`, so that one needs no second edit.

```bash
cd website
npm ci
npm run dev              # read it while you write
npm run check-snippets   # loads the examples with ../target/debug/handos
npm run films            # films the examples you changed; needs ffmpeg with libass
npm run build            # also finds broken links
```

Beside every script in the pages a film shows what it does. The site does not build
when a script and its film differ, so commit the new film with the script.

Search works in the built site and not in `npm run dev`; `npx astro preview` shows it.
Build with `SITE_URL=https://…` for a public address: it adds the sitemap and
canonical links.

Every change arrives by pull request. Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org/).
