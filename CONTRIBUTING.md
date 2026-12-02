# Contributing to Malak

## Build the workspace

Use macOS or Linux.
Install Git, Rust 1.95 or later with rustfmt and Clippy, and a C compiler for bundled SQLite.
Install Python 3.11 or later for recipes.
Set `MALAK_SOURCE` to the clone URL or local checkout path you received.

```sh
git clone "$MALAK_SOURCE" malak
cd malak
git switch -c my-change
cargo build --locked --workspace
```

## Add a test

Use the [test coverage map](docs/ACCEPTANCE.md) to find each guarantee and its test evidence.

Put the test next to the closest existing tests for the behavior you change.
Give the test a name that states the expected behavior.
Use existing fixture helpers where possible.
For example, add a name validation case in `crates/malak-layers/tests/names.rs`.
Run that integration test directly.

```sh
cargo test -p malak-layers --test names
```

## Change a recipe

Edit the recipe under `crates/malak/recipes/`.
The `recipes/` path at the repository root points there.
Check [the recipe guide](docs/RECIPES.md) for changes to arguments, output, or setup.
Update the guide if the documented behavior changes.
Add a case to `crates/malak/tests/recipes.rs` if the change needs coverage through the CLI.
Build and run those tests with Cargo.

```sh
cargo test -p malak --test recipes
```

After a change to the observe hook, replay its payloads.
Run its local board tests with the CLI you just built.
Use a short checkout path under directories that you or root own.
Make sure that only their owners can write to these directories.
A directory under your home is a typical choice.

```sh
(
    umask 077
    export PATH="$PWD/target/debug:$PATH"
    python3 -B -m unittest discover -s recipes/tests -v
)
```

Check changes to the release script in isolated Git repositories.

```sh
python3 -B -m unittest discover -s scripts/tests -v
```

## Public API and the board-only size

`docs/public-api.txt` lists the public API of the `malak` crate.
A test in `scripts/tests` fails if the crate differs from that file.
For a deliberate change, run `scripts/public_api.py --bless`.
Commit the new listing.
Describe the change in `CHANGELOG.md`.

The listing comes from rustdoc JSON and depends on the toolchain versions that CI pins.
Regenerate the listing in the same change as a toolchain version update.

`scripts/board-size` builds the board without the default features.
It fails if the board exceeds its budget or contains command-line, recipe or SQLite code.

## Propose a behavior change

Open a discussion or issue before a change to documented behavior.
Name the affected command or interface.
Explain what must change and why.
Give an example with a testable expected result.
Identify other behavior that depends on the existing rule.

Wait for the project owner to accept the change.
Document the updated behavior before implementation.
Link the decision in your pull request.

## How changes land

1. Start each change as an issue. Use the bug, feature or docs form. Report security problems privately (Security tab).
2. The maintainer applies one kind label (`bug`, `enhancement`, `docs`, `ci`, `flaky-test`) and an area label (`cli`, `mailbox`, `recipes`, `board`, `agents`).
3. Submit the fix as a pull request. Include `Fixes #N` in its description.
4. CI runs `scripts/check` on Linux. `main` accepts only pull requests with a green check. Do not push directly to `main`.
5. A merge closes the issue. Releases have tags from `main`. Release notes list the merged pull requests by label.

Maintainers with the private checkout can file public issues with
`internal/file-issue` and correct their bodies with `internal/edit-issue`.
See the private maintainer README for the arguments and examples.

## Sync fixes and cut releases

Maintainers open one public pull request per lane after its merge into private `main`.
Use a clean public clone.
Refresh local `main` and `origin/main` to the same public commit.
Run the maintainer commands from the private checkout.

```sh
internal/lane-merge NAME --sync
```

Include `Fixes #N` in the lane's commit messages.
The exporter scans and checks the filtered lane changes in a temporary checkout based on public `main`.
The public pull request describes the changes and checks, links the fixed issues, and inherits their labels.
For a batch of pending changes, run `internal/sync-pr --fixes 1 --fixes 2` with all the issue numbers.

After the required check is green, run `internal/merge-pr N` with the public pull request number.
It uses the pull request title as the squash commit subject.
It deletes the branch and verifies the commit's GitHub no-reply author.

Submit the release version update through the same sync process.
Run `internal/pre-cut vX.Y.Z` from the private checkout to save the changes and test evidence and request owner approval.
After the owner approves on the board, run `internal/cut-release vX.Y.Z`.
It verifies the approval, workspace version and successful push-triggered CI for the exact public `main` commit.
It pushes the tag and creates the GitHub release with generated notes.
It then publishes the workspace crates to crates.io from a temporary worktree at that tag.

If public `main` moves, rerun `pre-cut`.
Request approval for the new list.

Use `internal/cut-release --no-publish vX.Y.Z` for a GitHub-only release.
Use `internal/cut-release --publish-only vX.Y.Z` to resume crate publication
for an existing GitHub release. It skips versions already on crates.io.

## Commit and open a pull request

Keep each commit focused and make sure that it passes the checks.
Use an imperative subject of up to 60 characters, such as `Clarify worker report usage`.
Add a short body if the diff does not explain the reason.
Before each commit, run the formatting, Clippy, workspace test and documentation checks from the checkout root.

```sh
scripts/check
git diff
```

Stage only the files that belong in the commit.

If Git needs your identity, set `user.name` and `user.email` with `git config` in your clone before the commit.

Describe the behavior change and its reason in the pull request.
Link the issue or project owner's decision where applicable.
List the checks you ran and their results.
Include a regression test for a bug fix.
Update the example if a command or recipe changes how people use Malak.
