"""The GitHub side of the referee: which pull request plays next, and what happens after.

    python -m referee.github pick      choose a pull request and check it follows the rules
    python -m referee.github settle    record the result, and merge if it won

Both run from the main branch, never from the pull request. Text from a pull request
(title, branch name) is only ever handled as data.
"""

import argparse
import datetime
import json
import os
import pathlib
import subprocess

ALLOWED = "engine/"
MAX_ENGINE_BYTES = 25 << 20
TEAMS = {"claude": "Claude", "codex": "Codex", "grok": "Grok"}
FOOTER = "\n\n_Posted by the referee. [How matches are decided](../blob/main/referee/README.md)_"


def git(*args, check=True):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=check).stdout.strip()


def api(path, method="GET", **fields):
    command = ["gh", "api", "-X", method, path]
    if fields:
        command += ["--input", "-"]
    done = subprocess.run(command, input=json.dumps(fields) if fields else None, capture_output=True, text=True)
    if done.returncode:
        raise RuntimeError(f"{method} {path}: {done.stderr.strip()}")
    return json.loads(done.stdout) if done.stdout.strip() else None


def engine_tree(commit):
    """Identifies the exact contents of engine/ at a commit."""
    return git("rev-parse", f"{commit}:engine")


def team_of(branch):
    return TEAMS.get(branch.split("/")[0].lower(), "Other") if "/" in branch else "Other"


def rule_problems(base, head):
    """What stops this commit from playing. `base` is main."""
    problems = []
    fork_point = git("merge-base", base, head)
    # -z because git otherwise quotes unusual names, which could hide where a file is.
    changed = [f for f in git("diff", "--name-only", "--no-renames", "-z", fork_point, head).split("\0") if f]
    outside = [f for f in changed if not f.startswith(ALLOWED)]
    if outside:
        listed = ", ".join(f"`{f}`" for f in outside[:5])
        problems.append(f"It changes files outside `engine/`: {listed}. Only `engine/` can be changed by a competitor.")
    entries = [e.split(None, 4) for e in git("ls-tree", "-r", "-l", "-z", head, "engine").split("\0") if e]
    if any(mode not in ("100644", "100755") for mode, *_ in entries):
        problems.append("`engine/` contains a symbolic link or a submodule.")
    if sum(int(size) for _, _, _, size, _ in entries if size.isdigit()) > MAX_ENGINE_BYTES:
        problems.append(f"`engine/` is larger than {MAX_ENGINE_BYTES >> 20} MB.")
    if engine_tree(fork_point) != engine_tree(base):
        problems.append("The champion has changed since this branch started. Merge `main` into it to play the new one.")
    elif engine_tree(head) == engine_tree(base):
        problems.append("Its `engine/` is identical to the champion's, so there is nothing to play.")
    return problems


def next_to_play(pulls, ledger, base, repo):
    """The oldest pull request that has not been judged against the current champion."""
    champion = engine_tree(base)
    judged = {(r["sha"], r["champion"]) for r in ledger}
    for pr in sorted(pulls, key=lambda p: p["number"]):
        source = pr["head"]["repo"]
        if pr["draft"] or not source or source["full_name"].lower() != repo.lower():
            continue  # Pull requests from forks are left for a person to look at.
        if (pr["head"]["sha"], champion) not in judged:
            return pr
    return None


def read_ledger(path):
    path = pathlib.Path(path)
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def describe(r):
    """The comment that goes on the pull request."""
    if r["verdict"] == "refused":
        return "**Not played.**\n\n" + "\n".join(f"- {p}" for p in r["problems"])
    if r["verdict"] == "broken":
        why = r.get("reason") or "; ".join(r.get("forfeits", [])[:3])
        return f"**Broken: it did not build, or it lost by breaking the rules.**\n\n```\n{why[-1500:].replace('```', '')}\n```"
    head = {
        "accepted": "**It won. The gain is real.**",
        "rejected": "**Not merged. The match shows no real gain.**",
        "unproven": f"**Not merged. Still unclear after {r['games']} games.**",
    }[r["verdict"]]
    return (
        f"{head}\n\n{r['elo']:+.1f} ± {r['margin']:.1f} Elo over {r['games']} games "
        f"({r['wins']} won, {r['draws']} drawn, {r['losses']} lost) at {r['time_control']} seconds. "
        f"LLR {r['llr']:+.2f} for bounds {r['elo_bounds'][0]:g} to {r['elo_bounds'][1]:g}. "
        f"Took {r['minutes']:g} minutes. The games are attached to the workflow run."
    )


def scoreboard(ledger):
    """README.md of the results branch."""
    names = [*TEAMS.values(), "Other"]
    merged = [r for r in ledger if r.get("merged")]
    out = ["# Scoreboard", "", "Written by the referee after every match. Raw data: [results.jsonl](results.jsonl).", ""]
    out += ["| | Wins merged | Elo gained | Matches played |", "|---|---:|---:|---:|"]
    rows = []
    for name in names:
        own = [r for r in merged if r["team"] == name]
        played = sum(r["team"] == name and r["games"] > 0 for r in ledger)
        rows.append((sum(r["elo"] for r in own), len(own), name, played))
    for gained, wins, name, played in sorted(rows, key=lambda r: (-r[0], names.index(r[2]))):
        if name != "Other" or played:
            out.append(f"| {name} | {wins} | {gained:+.0f} | {played} |")
    out += ["", "Elo here is each win's own match estimate against the champion of the day, added up.", ""]
    out += ["## Matches", "", "| Date | PR | By | Result | Elo | Games |", "|---|---|---|---|---:|---:|"]
    for r in reversed([r for r in ledger if r["verdict"] != "refused"]):
        title = r["title"].replace("\\", "").replace("|", "/").replace("[", "(").replace("]", ")").replace("<", "&lt;")
        elo = f"{r['elo']:+.1f} ± {r['margin']:.1f}" if r["games"] else ""
        result = "merged" if r.get("merged") else r["verdict"]
        out.append(f"| {r['date'][:10]} | [#{r['pr']} {title}](../../pull/{r['pr']}) | {r['team']} | {result} | {elo} | {r['games']} |")
    return "\n".join(out) + "\n"


def output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a") as f:
        for key, value in values.items():
            f.write(f"{key}={value}\n")


def record(ledger_dir, entry):
    """Adds a line to the results branch and pushes it."""
    folder = pathlib.Path(ledger_dir)
    with open(folder / "results.jsonl", "a") as f:
        f.write(json.dumps(entry) + "\n")
    (folder / "README.md").write_text(scoreboard(read_ledger(folder / "results.jsonl")))
    run = lambda *a: subprocess.run(["git", "-C", str(folder), *a], check=True)  # noqa: E731
    run("add", "results.jsonl", "README.md")
    run("commit", "-qm", f"PR {entry['pr']}: {entry['verdict']}")
    run("push", "-q", "origin", "HEAD:results")


def entry_for(pr, champion, result):
    now = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")
    return {
        "date": now, "pr": pr["number"], "title": pr["title"], "team": team_of(pr["head"]["ref"]),
        "sha": pr["head"]["sha"], "champion": champion, "merged": False, **result,
    }  # fmt: skip


def comment(repo, number, text):
    api(f"repos/{repo}/issues/{number}/comments", "POST", body=text + FOOTER)


def pick(repo, ledger_dir):
    """Refuses pull requests that break a rule, until it finds one that can play."""
    base = "origin/main"
    ledger = pathlib.Path(ledger_dir) / "results.jsonl"
    pulls = api(f"repos/{repo}/pulls?state=open&base=main&per_page=100")
    while pr := next_to_play(pulls, read_ledger(ledger), base, repo):
        sha = pr["head"]["sha"]
        git("fetch", "-q", "origin", sha)
        problems = rule_problems(base, sha)
        if not problems:
            print(f"next: #{pr['number']} at {sha}")
            return output(found="true", number=pr["number"], sha=sha, champion=git("rev-parse", base))
        entry = entry_for(pr, engine_tree(base), {"verdict": "refused", "problems": problems, "games": 0})
        record(ledger_dir, entry)
        comment(repo, pr["number"], describe(entry))
    print("nothing to play")
    output(found="false")


def settle(repo, ledger_dir, number, sha, champion, result_file):
    result = json.loads(pathlib.Path(result_file).read_text())
    pr = api(f"repos/{repo}/pulls/{number}")
    pr["head"]["sha"] = sha  # What was tested, even if the branch has moved since.
    entry = entry_for(pr, engine_tree(champion), result)
    note = ""
    if result["verdict"] == "accepted":
        git("fetch", "-q", "origin", "main")
        if engine_tree("origin/main") != engine_tree(champion):
            note = "\n\nThe champion changed during the match, so it was not merged. Merge `main` to play again."
        else:
            try:
                # `sha` makes GitHub refuse if the branch moved after the match began.
                title = f"{pr['title']} (#{number})"
                message = f"{entry['team']}: {result['elo']:+.1f} ± {result['margin']:.1f} Elo over {result['games']} games"
                api(f"repos/{repo}/pulls/{number}/merge", "PUT", sha=sha, merge_method="squash",
                    commit_title=title, commit_message=message)  # fmt: skip
                entry["merged"] = True
                note = "\n\nMerged. This is the new champion."
            except RuntimeError as e:
                print(e)
                note = "\n\nIt could not be merged automatically, probably because the branch changed during the match."
    record(ledger_dir, entry)
    comment(repo, number, describe(entry) + note)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("action", choices=["pick", "settle"])
    p.add_argument("--ledger", required=True, help="a checkout of the results branch")
    p.add_argument("--number", type=int)
    p.add_argument("--sha")
    p.add_argument("--champion")
    p.add_argument("--result")
    a = p.parse_args()
    repo = os.environ["GITHUB_REPOSITORY"]
    if a.action == "pick":
        pick(repo, a.ledger)
    else:
        settle(repo, a.ledger, a.number, a.sha, a.champion, a.result)


if __name__ == "__main__":
    main()
