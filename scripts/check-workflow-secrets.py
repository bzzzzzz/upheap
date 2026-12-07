#!/usr/bin/env python3
"""Fails when a workflow uses a secret in a job that names no environment.

    scripts/check-workflow-secrets.py            # checks .github/workflows/*.yml
    scripts/check-workflow-secrets.py FILE...    # checks these files

A repository-level secret can be read by a workflow on any pushed branch, since a branch runs its own copy of the
workflow files. A secret kept in an environment is given only to a job that names the environment, from a ref the
environment admits (operations.md, "Secrets in GitHub Actions"). So every job that uses a secret must name one, and
this check catches the job that forgets. `secrets.GITHUB_TOKEN` is the run's own token, not a stored secret, and is
allowed anywhere.

It guards against a mistake, not an attack: a pull request can change this file. It reads the files by indentation
(jobs two spaces in, their keys four), which is how the workflows here are written, and has no dependencies.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# `secrets.NAME`, `secrets[...]`, and the whole context passed on, as in `toJSON(secrets)`.
# Not after a hyphen, which is a file name such as this script's.
SECRET_USE = re.compile(r"(?<![\w-])secrets(?:\.(\w+)|\s*[\[)])")
# `secrets:` on a job that calls a reusable workflow, which can't name an environment.
SECRETS_KEY = re.compile(r"^    secrets:")
JOB = re.compile(r"^  ([A-Za-z_][\w-]*):")
ENVIRONMENT = re.compile(r"^    environment:")


def find_problems(path: Path) -> list[str]:
    """The secret uses in `path` that sit outside a job with an environment, one message each."""
    job: str | None = None
    in_jobs = False
    uses: dict[str | None, list[int]] = {}
    with_environment: set[str] = set()

    for number, line in enumerate(path.read_text().splitlines(), start=1):
        if line.lstrip().startswith("#"):
            continue
        if re.match(r"^\S", line):
            in_jobs = line.startswith("jobs:")
            job = None
        elif in_jobs and (started := JOB.match(line)):
            job = started.group(1)
        if job is not None and ENVIRONMENT.match(line):
            with_environment.add(job)
        stored = any(match.group(1) != "GITHUB_TOKEN" for match in SECRET_USE.finditer(line))
        if stored or (job is not None and SECRETS_KEY.match(line)):
            uses.setdefault(job, []).append(number)

    problems = []
    for job, numbers in uses.items():
        if job in with_environment:
            continue
        where = f"job `{job}` names no environment" if job else "it is outside any job"
        problems += [f"{path}:{number}: a secret is used here, and {where}" for number in numbers]
    return problems


def main(arguments: list[str]) -> int:
    paths = [Path(argument) for argument in arguments] or sorted(Path(".github/workflows").glob("*.y*ml"))
    if not paths:
        print("No workflow files to check: run this from the repository root, or name the files.", file=sys.stderr)
        return 2
    problems = [problem for path in paths for problem in find_problems(path)]
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        print(
            "Keep the secret in an environment that admits only the refs that need it, and set `environment:` on "
            "the job (docs/operator/operations.md, \"Secrets in GitHub Actions\").",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
