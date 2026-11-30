#!/usr/bin/env python3
"""Finds code that opens files by path where agents' commands write.

Agents' commands write in their own folders (an agent's folder, its
checkout), in projects' folders (a pipe's inbox and outbox among them) and
in the workspace, and may leave a link there (or another name of one of the
person's files) for Claktory, which isn't contained, to read or write
through. Claktory opens what's in those places through
`factory_agent::own_files::OwnFolder` (`Home::agent_files` for an agent's
folder), which never follows a link on the way or at the file and refuses a
file with another name.

This lists every function in factoryd and factory-agent (tests left out)
that names such a place (`agent_dir(`, `chats::dir(`, `workspace()`, a
pipe's folder, a project's or folder's path, a task's log) and also reads,
writes, makes or removes something by path with std::fs, tokio::fs or
SQLite, unless the function is in REVIEWED below with why its path
operations can't go through a link an agent left. A function that's handed
such a path by another isn't seen: the check is a net for new code, not
proof.

    scripts/check-own-files.py      exits 1 and lists what it found
"""

import re
import subprocess
import sys

ROOTS = ("crates/factoryd/src/", "crates/factory-agent/src/")

FOLDER = re.compile(
    r"\bagent_dir\(|\bagent_files\(|\bchats::dir\(|\bown_folder_of\(|\btask\.log\b|\bbackground\.dir\b"
    r"|\bworkspace\(\)|\bpipes::folder\(|\bfolder\(factory, |\bproject_dir\(|\.path\.join\(|\bfolder\.path\b|\bproject\.path\b|\bplaced\("
)
RAW = re.compile(
    r"\bstd::fs::(?:write|read|read_to_string|copy|rename|hard_link|remove_file|create_dir|create_dir_all|File::open|File::create|OpenOptions)\b"
    r"|\bfs::(?:write|read|read_to_string|copy|rename|hard_link|remove_file|create_dir|create_dir_all)\("
    r"|\bFile::(?:open|create)\("
    r"|\bOpenOptions::new\(\)"
    r"|\btokio::fs::(?:write|read|read_to_string|copy|rename|hard_link|remove_file|create_dir|create_dir_all|File)\b"
    r"|\bConnection::open(?:_with_flags)?\("
)

# file: {function: why its path operations are safe}
REVIEWED = {
    "crates/factoryd/src/factory.rs": {
        "delete_agent": "removes the agent's folder itself; removing never follows a link inside it",
        "create_agent": "makes the agent's folder itself, in agents/, which no agent writes",
        "open": "makes the workspace itself and reads the settings, in Claktory's home",
        "open_with": "makes the workspace itself and reads the settings, in Claktory's home",
        "create_project": "makes the project's folder itself",
    },
    "crates/factoryd/src/apps/mod.rs": {
        "reconcile": "makes an app's data folder, in Claktory's home, where no agent writes",
    },
    "crates/factoryd/src/move_export.rs": {
        "deleted_by": "reads the settings, in Claktory's home",
    },
    "crates/factoryd/src/move_import/mod.rs": {
        "repath_config": "reads the settings of the home being moved in, before any of its agents runs",
        "restore_folder": "writes the home being moved in, before any of its agents runs",
        "verify": "reads the settings and records of the home being moved in, before any of its agents runs",
    },
    "crates/factoryd/src/extensions/database/sql.rs": {
        "open": "checks the file with OwnFolder first, then SQLite opens it from the folder's real place with SQLITE_OPEN_NOFOLLOW; create_dir_all makes the agent's folder itself",
    },
    "crates/factoryd/src/pipes/curator.rs": {
        "*": "makes the agent's folder itself",
    },
    "crates/factoryd/src/fork/mod.rs": {
        "start_over": "removes the conversation's files directly in the agent's folder, and removing never follows a link at the name",
    },
    "crates/factoryd/src/annotations/ink.rs": {
        "publish": "reads the ink blob from Claktory's own store; what it writes in the agent's folder goes through OwnFolder",
    },
    "crates/factoryd/src/pipes/mod.rs": {
        "unchanged": "a file read again is sent only when its SHA-256 is the one recorded when the agent sent it",
    },
    "crates/factoryd/src/computers/checkouts.rs": {
        "bring_others": "removes its own bundle, in Claktory's computers folder, where no agent writes",
    },
    "crates/factoryd/src/computers/moves.rs": {
        "come_home": "removes its own bundle, in Claktory's computers folder; the agent's task numbers go through OwnFolder (repos::seed_tasks)",
    },
    "crates/factoryd/src/errands/screenshot.rs": {
        "a_screenshot_is_kept_as_the_very_picture_the_model_gets_privately_and_only_the_newest_twenty": "a test, in a home of its own",
    },
    "crates/factoryd/src/user_apps/mod.rs": {
        "incarnation": "create_dir_all makes the agent's folder itself; the rest goes through OwnFolder, or links without following (hard_link_no_follow)",
    },
}

FUNCTION = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)")
STRING = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'')


def tracked():
    listed = subprocess.run(["git", "ls-files", *ROOTS], capture_output=True, text=True, check=True)
    return [path for path in listed.stdout.split("\n") if path.endswith(".rs") and "/tests" not in path]


def code(line):
    return STRING.sub('""', line.split("//", 1)[0])


def functions(lines):
    """(name, first line, the body's lines) of each function outside test modules."""
    found = []
    depth = 0
    skip_below = None
    test_next = False
    current = None
    for number, raw in enumerate(lines, 1):
        line = code(raw)
        if skip_below is None and "#[cfg(test)]" in raw:
            test_next = True
        start = FUNCTION.match(line)
        if test_next and re.match(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{", line):
            skip_below = depth
            test_next = False
        elif start and current is None and skip_below is None:
            current = (start.group(1), number, depth, [])
            test_next = False
        if current is not None:
            current[3].append(line)
        depth += line.count("{") - line.count("}")
        if current is not None and depth <= current[2] and ("}" in line or line.rstrip().endswith(";")):
            found.append((current[0], current[1], current[3]))
            current = None
        if skip_below is not None and depth <= skip_below and "}" in line:
            skip_below = None
    return found


def main():
    problems = []
    for path in tracked():
        with open(path, encoding="utf-8", errors="replace") as source:
            lines = source.read().split("\n")
        reviewed = REVIEWED.get(path, {})
        for name, number, body in functions(lines):
            text = "\n".join(body)
            if not FOLDER.search(text) or not RAW.search(text):
                continue
            if name in reviewed or "*" in reviewed:
                continue
            raw = sorted({match.group(0) for match in RAW.finditer(text)})
            problems.append(f"{path}:{number}: {name} names an agent's folder and uses {', '.join(raw)}")
    if problems:
        print("Open files where agents' commands write through OwnFolder (Home::agent_files for an agent's folder), or add the function to REVIEWED with why it's safe:")
        print("\n".join(problems))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
