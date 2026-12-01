"""Export a checked build tag or private main to a local public repository."""

import argparse
import ast
from contextlib import contextmanager
from dataclasses import dataclass
import fcntl
import io
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import tempfile
import tokenize

from process_cleanup import cleanup_on_interrupt, command_process, private_check_run
from release_identity import identity_environment, release_identity


class ReleaseError(Exception):
    pass


VERSION = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
EMAIL = re.compile(rb"[a-z0-9][a-z0-9.!#$%&'*+/=?^_`{|}~-]*@[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,}", re.I)
SIGNATURES = {
    "private specification reference": re.compile(
        rb"""
        (?i:\bspec\.md\b)
        |(?<![\w.])[A-Z]{1,2}\.[0-9]+(?:\.[0-9]+)*\b
        |(?:\xc2\xa7)+[ \t]*[0-9]+(?:\.[0-9]+)*\b
        |(?i:\b(?:spec(?:ification)?(?:\s+sections?)?|section))\s+`?[0-9]+(?:\.[0-9]+)*\b
        |(?i:\bsections?)\s+`?[A-Z](?![\w/])
        |(?i:\bsections)\s+`?[0-9]+(?:\.[0-9]+)+\b
        |(?i:\bdecisions?)\s+\#?[ \t]*[0-9]+\b(?!\.[.0-9])
        |(?i:\(answers?)\s+[0-9]+\b
        |\bQ[0-9]+\b(?![.0-9]|[ \t,]*[-+0-9.])
        |\bR-[0-9]{3}\b
        """,
        re.X,
    ),
    "private key": re.compile(rb"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----"),
    "secret": re.compile(
        rb"\b(?:(?:AKIA|ASIA)[A-Z0-9]{16}|gh[pousr]_[A-Za-z0-9_]{20,}"
        rb"|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}"
        rb"|sk_(?:live|test)_[A-Za-z0-9]{12,}|sk-[A-Za-z0-9_-]{20,}"
        rb"|AIza[A-Za-z0-9_-]{35})\b"
        rb"""|\b(?:[a-z0-9_]*[_-])?(?:token|secret|password|api[_-]?key|secret[_-]?key|access[_-]?key)["']?"""
        rb"""\s*[:=]\s*["']?[a-z0-9+/=_-]{8,}(?=["'\r\n# \t]|$)""",
        re.I,
    ),
    "absolute home path": re.compile(rb"(?:/(?:Users|home|root)/|[A-Z]:[\\/]Users[\\/])", re.I),
    "seat file": re.compile(
        rb"(?:\A\x89\x01\x01[\x01\x02][\x60-\x7b](?:.{0,3}?)(?:unix:|vsock:)"
        rb"|\A\x84\x01[\x60-\x7b](?:.{0,3}?)unix:)"
        rb".*\x58\x20.{32}\Z",
        re.S,
    ),
}
COAUTHORS = (
    ("Claude Opus 5.5", "anthropic.com"),
    ("Codex Sol 6.2", "openai.com"),
)
# The lead-approved paired audit wording is also an internal comparison.
# Keep this exception exact and local; arbitrary string edits remain code edits.
CODE_REFERENCE_REPLACEMENTS = {
    # fresh-state-authority: both the producer and comparison must change.
    PurePosixPath("crates/malak/src/cli/caller_policy.rs"): (
        b"unseated owner; decision " + b"164 needs no prompt",
        b"unseated owner; fresh state needs no prompt",
        2,
    ),
}


def git(repo, *args, env, **kwargs):
    return subprocess.run(
        ["git", "-C", repo, "-c", "core.hooksPath=/dev/null", *args],
        env=env,
        check=True,
        **kwargs,
    )


def git_output(repo, *args, env, **kwargs):
    return git(repo, *args, env=env, stdout=subprocess.PIPE, **kwargs).stdout


def resolve(repo, ref, env):
    try:
        return git_output(repo, "rev-parse", "--verify", "--quiet", ref, env=env).strip()
    except subprocess.CalledProcessError as error:
        if error.returncode == 1:
            return None
        raise


def run_check(checkout, description, env, log=None):
    try:
        command = [checkout / "scripts/check"]
        capture = {} if log is None else {"stdout": subprocess.PIPE, "stderr": subprocess.STDOUT}
        with private_check_run(env) as check_env, \
                command_process(command, cwd=checkout, env=check_env, **capture) as check:
            if log is not None:
                for line in check.stdout:
                    log.write(line)
                    sys.stdout.buffer.write(line)
                    sys.stdout.buffer.flush()
            if check.wait():
                raise subprocess.CalledProcessError(check.returncode, command)
            if log is not None:
                log.seek(0)
    except (OSError, subprocess.CalledProcessError) as error:
        raise ReleaseError(f"scripts/check failed at {description}") from error


@contextmanager
def checked_worktree(repo, checkout, commit, env):
    checkout = checkout.resolve()
    try:
        git(repo, "worktree", "add", "--quiet", "--detach", checkout, commit, env=env)
        yield checkout
    finally:
        # An interrupted add can leave a registration before checkout completes.
        worktrees = git_output(repo, "worktree", "list", "--porcelain", "-z", env=env)
        if b"worktree " + os.fsencode(checkout) in worktrees.split(b"\0"):
            # Git can leave its own initializing lock on the registered worktree.
            git(repo, "worktree", "remove", "--force", "--force", checkout, env=env)


def run_tag_check(build, commit, scratch, env):
    with checked_worktree(build, scratch / "check", commit, env) as checkout:
        run_check(checkout, "the build tag", env)


def exclusions(build, commit, env):
    manifest = git_output(build, "show", commit + b":.release-exclude", env=env)
    return exclusion_paths(manifest)


def exclusion_paths(manifest):
    paths = set()
    for line in os.fsdecode(manifest).splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            path = PurePosixPath(line)
            if path.is_absolute() or ".." in path.parts or not path.parts:
                raise ReleaseError(f"invalid path in .release-exclude: {line!r}")
            paths.add(path)
    return paths


def is_excluded(path, excluded):
    return any(part in excluded for part in (path, *path.parents))


def archived_files(build, commit, scratch, env, excluded):
    with tempfile.TemporaryFile(dir=scratch) as archive:
        git(build, "archive", "--format=tar", commit, env=env, stdout=archive)
        archive.seek(0)
        with tarfile.open(fileobj=archive, mode="r:") as tree:
            for member in tree:
                path = PurePosixPath(member.name)
                if member.isdir() or is_excluded(path, excluded):
                    continue
                if member.issym():
                    yield path, b"120000", os.fsencode(member.linkname)
                elif member.isfile():
                    with tree.extractfile(member) as contents:
                        mode = b"100755" if member.mode & 0o111 else b"100644"
                        yield path, mode, contents.read()
                else:
                    raise ReleaseError(f"unsupported archive entry: {str(path)!r}")


def private_reference_paths(files):
    pattern = SIGNATURES["private specification reference"]
    return {path for path, _mode, contents in files
            if pattern.search(os.fsencode(path)) or pattern.search(contents)}


def check_private_references(root):
    """Check tracked working files, with the export's path exclusions."""
    excluded = exclusion_paths((root / ".release-exclude").read_bytes())
    paths = git_output(root, "ls-files", "--cached", "-z", env=os.environ).split(b"\0")
    files = []
    for name in paths:
        path = PurePosixPath(os.fsdecode(name))
        if not name or is_excluded(path, excluded):
            continue
        source = root / path
        if source.is_symlink():
            files.append((path, b"120000", os.fsencode(os.readlink(source))))
        elif source.is_file():
            files.append((path, b"100644", source.read_bytes()))
    findings = private_reference_paths(files)
    if findings:
        raise ReleaseError("private specification references in exported files:\n" +
                           "\n".join(f"  {str(path)!r}" for path in sorted(findings)))


def prose_projection(source, comments, literals=()):
    """Retain every code line exactly, including lines inside string literals."""
    removed = bytearray(len(source))
    protected = bytearray(len(source))
    for start, end in comments:
        removed[start:end] = b"\1" * (end - start)
    for start, end in literals:
        protected[start:end] = b"\1" * (end - start)
    result = []
    offset = 0
    for line in source.splitlines(keepends=True):
        end = offset + len(line)
        kept = "".join(char for index, char in enumerate(line, offset) if not removed[index])
        if kept.strip() or any(protected[offset:end]):
            result.append(kept.rstrip("\r\n"))
        offset = end
    return result


def python_projection(source):
    lines = source.splitlines(keepends=True)
    offsets = [0]
    for line in lines:
        offsets.append(offsets[-1] + len(line))

    def position(row, column):
        return offsets[row - 1] + column

    comments, literals = [], []
    for token in tokenize.generate_tokens(io.StringIO(source).readline):
        span = (position(*token.start), position(*token.end))
        if token.type == tokenize.COMMENT:
            # Encoding declarations and the interpreter line affect execution.
            if not (token.start[0] <= 2 and (
                    re.search(r"coding[:=]", token.string) or token.string.startswith("#!"))):
                comments.append(span)
        elif token.type == tokenize.STRING or tokenize.tok_name[token.type].startswith(("FSTRING_", "TSTRING_")):
            literals.append(span)
    tree = ast.parse(source)
    for node in ast.walk(tree):
        if not isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        if not node.body or not isinstance(node.body[0], ast.Expr):
            continue
        value = node.body[0].value
        if not isinstance(value, ast.Constant) or not isinstance(value.value, str):
            continue
        # AST columns count UTF-8 bytes; tokenize columns count characters.
        start = len(lines[value.lineno - 1].encode()[:value.col_offset].decode())
        end = len(lines[value.end_lineno - 1].encode()[:value.end_col_offset].decode())
        span = (position(value.lineno, start), position(value.end_lineno, end))
        comments.append(span)
        literals = [(a, b) for a, b in literals if not (span[0] <= a and b <= span[1])]
    return prose_projection(source, comments, literals)


def rust_projection(source):
    comments, literals = [], []
    raw_string = re.compile(r'(?:b|c)?r(#{0,255})"')
    character = re.compile(r"(?:b)?'(?:\\u\{[0-9a-fA-F_]+\}|\\x[0-9a-fA-F]{2}|\\.|[^'\\])'")
    index = 0
    while index < len(source):
        start = index
        if source.startswith("//", index):
            end = source.find("\n", index)
            index = len(source) if end < 0 else end
            comments.append((start, index))
        elif source.startswith("/*", index):
            depth = 1
            index += 2
            while depth and index < len(source):
                if source.startswith("/*", index):
                    depth += 1
                    index += 2
                elif source.startswith("*/", index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
            if depth:
                raise ValueError("unterminated Rust comment")
            comments.append((start, index))
        else:
            raw = raw_string.match(source, index)
            char = character.match(source, index)
            if raw:
                closing = '"' + raw[1]
                end = source.find(closing, raw.end())
                if end < 0:
                    raise ValueError("unterminated Rust raw string")
                index = end + len(closing)
            elif char:
                index = char.end()
            elif source[index] == '"':
                index += 1
                while index < len(source) and source[index] != '"':
                    index += 2 if source[index] == "\\" else 1
                if index >= len(source):
                    raise ValueError("unterminated Rust string")
                index += 1
            else:
                index += 1
                continue
            literals.append((start, index))
    return prose_projection(source, comments, literals)


def text_only_change(path, before, after, mode):
    if b"\0" in before or b"\0" in after:
        return False
    try:
        old, new = before.decode("utf-8"), after.decode("utf-8")
        if path.suffix in {".md", ".txt"} or path.name in {"README", "LICENSE"}:
            return mode == b"100644" and not before.startswith(b"#!") and not after.startswith(b"#!")
        if path.suffix == ".py" or before.startswith(b"#!/usr/bin/env python3"):
            return python_projection(old) == python_projection(new)
        if path.suffix == ".rs":
            if replacement := CODE_REFERENCE_REPLACEMENTS.get(path):
                phrase, wording, count = replacement
                if before.count(phrase) == count and after.count(wording) == count and phrase not in after:
                    old = before.replace(phrase, wording).decode("utf-8")
            return rust_projection(old) == rust_projection(new)
    except (UnicodeError, SyntaxError, tokenize.TokenError, ValueError):
        return False
    return False


def validate_text_changes(before, after):
    """Allow only reference-bearing text changes; preserve code, paths and modes."""
    old = {path: (mode, contents) for path, mode, contents in before}
    new = {path: (mode, contents) for path, mode, contents in after}
    if old.keys() != new.keys():
        raise ReleaseError("text patch cannot add, delete or rename files")
    allowed = private_reference_paths(before)
    changed = []
    for path, (mode, contents) in old.items():
        new_mode, new_contents = new[path]
        if mode != new_mode:
            raise ReleaseError(f"text patch cannot change file mode: {str(path)!r}")
        if contents == new_contents:
            continue
        if path not in allowed or mode not in {b"100644", b"100755"}:
            raise ReleaseError(f"text patch can only change files with private references: {str(path)!r}")
        if not text_only_change(path, contents, new_contents, mode):
            raise ReleaseError(f"text patch changes code or unsupported text: {str(path)!r}")
        changed.append(str(path))
    if private_reference_paths(after):
        raise ReleaseError("text patch leaves private specification references")
    return sorted(changed)


def apply_export_patch(files, patch, checkout, scratch, env, description, *, reverse=False):
    with tempfile.TemporaryDirectory(prefix="patch-", dir=scratch) as folder:
        index = Path(folder) / "index"
        tree = release_tree(checkout, files, index, env)
        index_env = {**env, "GIT_INDEX_FILE": str(index)}
        direction = ("--reverse",) if reverse else ()
        try:
            git(checkout, "apply", "--cached", "--whitespace=nowarn", *direction, "-",
                input=patch, env=index_env, stderr=subprocess.PIPE)
        except subprocess.CalledProcessError as error:
            raise ReleaseError(f"{description} does not apply to the filtered export") from error
        patched_tree = git_output(checkout, "write-tree", env=index_env).strip()
        patched = list(archived_files(checkout, patched_tree, scratch, env, set()))
        return patched, tree != patched_tree


def apply_text_patch(files, patch, checkout, scratch, env):
    patched, _changed = apply_export_patch(files, patch.read_bytes(), checkout, scratch, env, "text patch")
    changed = validate_text_changes(files, patched)
    if not changed:
        raise ReleaseError("text patch makes no changes")
    return patched, changed


@dataclass(frozen=True)
class CarriedChange:
    name: str
    introduced: bytes
    patch: bytes


def load_carried_changes(build, env):
    """Read the current reviewed registry, including for historical exports."""
    changes = []
    for path in sorted((build / "internal/carried").glob("*.diff")):
        header, separator, patch = path.read_bytes().partition(b"\n")
        match = re.fullmatch(rb"Introduced-by: ([0-9a-f]{40}|[0-9a-f]{64})", header)
        if not separator or not match:
            raise ReleaseError(f"carried change {path.name!r} needs an Introduced-by: FULL_SHA first line")
        introduced = match[1]
        if resolve(build, introduced + b"^{commit}", env) != introduced:
            raise ReleaseError(f"carried change {path.name!r} has an unknown introducing commit")
        # Inspect both directions: --numstat reports only the destination of a
        # rename, so the reverse check also covers its source path.
        for direction in ((), ("--reverse",)):
            try:
                stats = git_output(build, "apply", "--numstat", "-z", *direction, "-",
                                   input=patch, env=env, stderr=subprocess.PIPE)
            except subprocess.CalledProcessError as error:
                raise ReleaseError(f"invalid carried change {path.name!r}") from error
            if not stats:
                raise ReleaseError(f"carried change {path.name!r} makes no changes")
            for row in stats.rstrip(b"\0").split(b"\0"):
                name = PurePosixPath(os.fsdecode(row.split(b"\t", 2)[2]))
                parts = name.parts
                allowed = (len(parts) >= 2 and parts[0] == ".github") or (
                    len(parts) >= 4 and parts[0] == "crates" and parts[2] == "tests") or (
                    len(parts) >= 3 and parts[:2] == ("scripts", "tests"))
                if name.is_absolute() or ".." in parts or not allowed:
                    raise ReleaseError(f"carried change {path.name!r} touches a path outside .github/ "
                                       f"or crates/*/tests/ or scripts/tests/: {str(name)!r}")
        changes.append(CarriedChange(path.name, introduced, patch))
    return tuple(changes)


def is_ancestor(build, ancestor, descendant, env):
    result = subprocess.run(["git", "-C", build, "merge-base", "--is-ancestor", ancestor, descendant],
                            env=env, stderr=subprocess.PIPE)
    if result.returncode not in (0, 1):
        raise ReleaseError("cannot establish carried change ancestry")
    return result.returncode == 0


def carried_changes_for(build, commit, changes, env):
    active = []
    for change in changes:
        if is_ancestor(build, change.introduced, commit, env):
            continue
        if not is_ancestor(build, commit, change.introduced, env):
            raise ReleaseError(f"carried change {change.name!r} has an unrelated introducing commit")
        active.append(change)
    return tuple(active)


def apply_carried_changes(files, changes, checkout, scratch, env, *, reverse=False):
    for change in reversed(changes) if reverse else changes:
        files, changed = apply_export_patch(files, change.patch, checkout, scratch, env,
                                            f"carried change {change.name!r}", reverse=reverse)
        if not changed:
            raise ReleaseError(f"carried change {change.name!r} makes no changes")
    return files


def carried_changes_in(files, changes, checkout, scratch, env):
    """Find the reviewed carries already present, peeling chains in reverse order."""
    present = []
    for change in reversed(changes):
        try:
            uncarried = apply_carried_changes(files, (change,), checkout, scratch, env, reverse=True)
        except ReleaseError:
            continue
        files = uncarried
        present.append(change)
    return tuple(reversed(present))


def scan(files, author_email, allowed_emails=frozenset()):
    findings = []
    for path, mode, contents in files:
        encoded_path = os.fsencode(path)
        items = (encoded_path, contents)
        names = (path, PurePosixPath(os.fsdecode(contents))) if mode == b"120000" else (path,)
        reasons = {
            name for name, pattern in SIGNATURES.items()
            if any(pattern.search(item) for item in items)
        }
        for name in names:
            basename = name.name.lower()
            if ".malak" in (part.lower() for part in name.parts):
                reasons.add(".malak state")
            if basename == "handover" or re.search(r"\.seat(?:\.|$)", basename):
                reasons.add("handover file")
            if basename in {"owner.credential", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"}:
                reasons.add("private key")
        if any(email != author_email and email.lower() not in allowed_emails
               for item in items for email in EMAIL.findall(item)):
            reasons.add("email address other than the author")
        if reasons:
            findings.append(f"  {str(path)!r}: {', '.join(sorted(reasons))}")
    if findings:
        raise ReleaseError("release export contains private material:\n" + "\n".join(findings))


def git_path(repo, option, env):
    path = git_output(repo, "rev-parse", "--path-format=absolute", option, env=env)
    return Path(os.fsdecode(path.removesuffix(b"\n"))).resolve()


def existing_release_repo(build, release, env):
    if build == release or build in release.parents or release in build.parents:
        raise ReleaseError("choose a separate release repository")
    if not release.exists():
        return False
    dot_git = release / ".git"
    if dot_git.is_dir() and not dot_git.is_symlink():
        if git_path(build, "--git-common-dir", env) == git_path(release, "--git-common-dir", env):
            raise ReleaseError("the build repository cannot also be the release repository")
        if git_path(release, "--show-toplevel", env) == release:
            return True
    if not release.is_dir() or any(release.iterdir()):
        raise ReleaseError("release path must be a Git repository or an empty directory")
    return False


def release_tree(repo, files, index, env):
    index_env = {**env, "GIT_INDEX_FILE": str(index)}
    index_entries = []
    for path, mode, data in files:
        blob = git_output(repo, "hash-object", "-w", "--stdin", input=data, env=env).strip()
        index_entries.append(mode + b" " + blob + b"\t" + os.fsencode(path) + b"\0")
    git(repo, "update-index", "-z", "--index-info", input=b"".join(index_entries), env=index_env)
    return git_output(repo, "write-tree", env=index_env).strip()


def export_commit(repo, tree, parent, message, identity, env):
    parents = ("-p", parent) if parent else ()
    return git_output(repo, "commit-tree", "--no-gpg-sign", tree, *parents,
                      input=message.encode(), env=identity_environment(env, identity)).strip()


def require_clean(repo, env):
    if git_output(repo, "--no-optional-locks", "status", "--porcelain", "--untracked-files=all",
                  "--ignored", env=env):
        raise ReleaseError("release repository has local changes")


def publish(repo, tag, files, scratch, identity, env):
    # Serialize publishers before taking the parent and updating its checkout.
    with (repo / ".git" / "malak-release.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        ref = f"refs/tags/{tag}"
        if resolve(repo, ref, env):
            return False
        require_clean(repo, env)
        parent = resolve(repo, "HEAD", env)
        old_tree = resolve(repo, "HEAD^{tree}", env)
        if old_tree is None:
            old_tree = git_output(repo, "mktree", input=b"", env=env).strip()
        tree = release_tree(repo, files, scratch / "index", env)
        trailers = [f"Co-authored-by: {person} <noreply@{domain}>" for person, domain in COAUTHORS]
        message = "\n".join((f"Malak {tag}", "", *trailers, ""))
        commit = export_commit(repo, tree, parent, message, identity, env)
        previous = parent or b"0" * len(commit)
        updates = b"update HEAD %s %s\ncreate %s %s\n" % (commit, previous, ref.encode(), commit)
        git(repo, "read-tree", "-m", "-u", old_tree, tree, env=env)
        try:
            git(repo, "update-ref", "--stdin", input=updates, env=env)
        except subprocess.CalledProcessError:
            git(repo, "read-tree", "-m", "-u", tree, old_tree, env=env)
            raise
    return True


def incremental_base(repo, branch, env):
    require_clean(repo, env)
    if resolve(repo, f"refs/heads/{branch}", env):
        raise ReleaseError(f"release branch {branch!r} already exists")
    main = resolve(repo, "refs/heads/main^{commit}", env)
    origin_main = resolve(repo, "refs/remotes/origin/main^{commit}", env)
    if main is None or main != origin_main:
        local = os.fsdecode(main or b"missing")
        upstream = os.fsdecode(origin_main or b"missing")
        raise ReleaseError(
            f"main ({local}) must match origin/main ({upstream}). "
            "Fetch origin and fast-forward local main before retrying."
        )
    return main


def check_branch(repo, branch, env):
    try:
        validated = git_output(repo, "check-ref-format", "--branch", branch,
                               env=env, stderr=subprocess.DEVNULL)
    except subprocess.CalledProcessError:
        validated = None
    if validated != os.fsencode(branch) + b"\n":
        raise ReleaseError(f"invalid release branch name: {branch!r}")


def check_export(checkout, message, files, scratch, identity, env, log):
    tree = release_tree(checkout, files, scratch / "check-index", env)
    commit = export_commit(checkout, tree, None, message, identity, env)
    git(checkout, "switch", "--quiet", "--detach", commit, env=env)
    run_check(checkout, "the clean release export", env, log)


def lane_files(build, parent, public, base, files, excluded, checkout, scratch, identity, env):
    parent_files = archived_files(build, parent, scratch, env, exclusions(build, parent, env))
    parent_tree = release_tree(checkout, parent_files, scratch / "parent-index", env)
    parent_commit = export_commit(checkout, parent_tree, None, "Lane parent\n", identity, env)
    lane_tree = release_tree(checkout, files, scratch / "lane-index", env)
    lane_commit = export_commit(checkout, lane_tree, parent_commit, "Lane change\n", identity, env)

    git(checkout, "fetch", "--quiet", "--no-tags", "--no-recurse-submodules", public, base, env=env)
    base_tree = resolve(checkout, base + b"^{tree}", env)
    public_commit = export_commit(checkout, base_tree, parent_commit, "Public main\n", identity, env)
    try:
        merged = git_output(checkout, "merge-tree", "--write-tree", public_commit, lane_commit, env=env)
    except subprocess.CalledProcessError as error:
        if error.returncode != 1:
            raise
        raise ReleaseError(
            "the lane conflicts with public main\n"
            "  Next    Sync any prerequisite lane and refresh the public clone, "
            "or export the pending changes together."
        ) from error
    tree = merged.splitlines()[0]
    if tree == base_tree:
        raise ReleaseError("the lane has no changes to export on public main")
    return list(archived_files(checkout, tree, scratch, env, excluded))


def publish_incremental(repo, branch, base, message, files, scratch, identity, env):
    with (repo / ".git" / "malak-release.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if incremental_base(repo, branch, env) != base:
            raise ReleaseError("main changed while checking the release export; retry the export")
        tree = release_tree(repo, files, scratch / "index", env)
        commit = export_commit(repo, tree, base, message, identity, env)
        git(repo, "switch", "--quiet", "--create", branch, commit, env=env)


def export_release(tag, release, branch, fixes, allow_email, *, source_commit=None, lane_parent=None,
                   settings_file=None, check_log=None, public_base=None, text_patch=None,
                   carried_changes=None, allowed_emails=frozenset()):
    # Inherited Git repository and index overrides must never redirect a command
    # from the build or release repository named by this script.
    local_vars = subprocess.check_output(["git", "rev-parse", "--local-env-vars"], text=True)
    overrides = set(local_vars.splitlines())
    env = {key: value for key, value in os.environ.items() if key not in overrides}
    env["GIT_NO_REPLACE_OBJECTS"] = "1"
    build = git_path(Path(__file__).resolve().parents[1], "--show-toplevel", env)
    source = source_commit or (f"refs/tags/{tag}" if tag is not None else "refs/heads/main")
    commit = resolve(build, f"{source}^{{commit}}", env)
    if commit is None:
        if tag is None:
            raise ReleaseError("private main does not exist or does not point to a commit")
        raise ReleaseError(f"build tag {tag} does not exist or does not point to a commit")
    if carried_changes is None:
        carried_changes = load_carried_changes(build, env)
    carried = carried_changes_for(build, commit, carried_changes, env) if branch is not None else ()
    release = release.expanduser().resolve()
    existing = existing_release_repo(build, release, env)
    if branch is not None:
        if not existing:
            raise ReleaseError("--onto must name an existing Git clone")
        check_branch(release, branch, env)
        base = incremental_base(release, branch, env)
        if public_base is not None and base != os.fsencode(public_base):
            raise ReleaseError("public main changed while preparing the pull request; retry the export")
    elif existing and resolve(release, f"refs/tags/{tag}", env):
        print(f"{tag} is already in the release repository.")
        return
    settings_file = settings_file or Path(
        env.get("MALAK_INTERNAL_SETTINGS") or build / "internal/settings.toml").expanduser()
    identity = release_identity(release if existing else None, settings_file, env, allow_email)
    with cleanup_on_interrupt(), tempfile.TemporaryDirectory(prefix="malak-release-") as temp:
        scratch = Path(temp)
        if branch is None:
            run_tag_check(build, commit, scratch, env)
        excluded = exclusions(build, commit, env)
        files = list(archived_files(build, commit, scratch, env, excluded))
        if branch is not None:
            title = f"Malak {tag}" if tag is not None else "Sync main"
            message = "\n".join((title, "", *(f"Fixes #{issue}" for issue in fixes), ""))
            checkout = scratch / "check"
            git(scratch, "init", "--quiet", checkout, env=env)
            if lane_parent is not None:
                files = lane_files(build, os.fsencode(lane_parent), release, base, files,
                                   excluded, checkout, scratch, identity, env)
            patched = []
            if text_patch is not None:
                files, patched = apply_text_patch(files, text_patch, checkout, scratch, env)
            files = apply_carried_changes(files, carried, checkout, scratch, env)
            scan(files, os.fsencode(identity[1]), allowed_emails)
            check_export(checkout, message, files, scratch, identity, env, check_log)
            publish_incremental(release, branch, base, message, files, scratch, identity, env)
            print(f"Created {title} on {branch} in {release}.")
            return patched, [change.name for change in carried]
        scan(files, os.fsencode(identity[1]), allowed_emails)
        if not existing:
            git(build, "init", "--quiet", release, env=env)
        if publish(release, tag, files, scratch, identity, env):
            print(f"Created Malak {tag} in {release}.")
        else:
            print(f"{tag} is already in the release repository.")


def issue_number(text):
    number = text.lstrip("0")
    if not re.fullmatch(r"[0-9]+", text) or not number:
        raise argparse.ArgumentTypeError("issue number must be a positive integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("tag", nargs="?", help="build tag in vX.Y.Z form")
    parser.add_argument("--sync", action="store_true", help="export private main instead of a tag")
    destination = parser.add_mutually_exclusive_group()
    destination.add_argument("--release-repo", type=Path,
                             default=Path.home() / "Projects/malak-release",
                             help="repository for the local tagged export")
    destination.add_argument("--onto", type=Path, help="public clone for an incremental export")
    parser.add_argument("--branch", help="new branch in the public clone")
    parser.add_argument("--fixes", action="append", type=issue_number, metavar="ISSUE",
                        help="positive issue number to close, repeatable")
    parser.add_argument("--allow-email", action="store_true", help="allow an email outside GitHub's no-reply domain")
    args = parser.parse_args()
    if args.sync:
        if args.tag is not None:
            parser.error("--sync does not take a build tag")
        if args.onto is None:
            parser.error("--sync requires --onto")
    elif args.tag is None or not VERSION.fullmatch(args.tag):
        parser.error("tag must be in vX.Y.Z form")
    if args.onto is not None:
        if args.branch is None or not args.fixes:
            parser.error("--onto requires --branch and at least one --fixes issue number")
    elif args.branch is not None or args.fixes:
        parser.error("--branch and --fixes require --onto")
    try:
        export_release(args.tag, args.onto or args.release_repo, args.branch, args.fixes, args.allow_email)
    except (ReleaseError, OSError, subprocess.CalledProcessError, tarfile.TarError, ValueError) as error:
        sys.exit(f"release: {error}")


if __name__ == "__main__":
    main()
