# Instructions: committing the Lodestone patch series

You are committing a prepared, already validated series of 40 patches to the owner's Lodestone
repository: **one patch per date in `COMMIT-SCHEDULE.md`, in order, one commit per patch, then
push**. You do not write or change any code. Your only job is to apply the next patch, check it,
commit it with the given message, and push.

## Where things are (Windows, this machine)

| What | Path |
|---|---|
| Patch files, numbered in order | `C:\Users\LENOVO\lodestone-patches\patches\0001-....patch` to `0040-....patch` |
| Dates and commit titles | `C:\Users\LENOVO\lodestone-patches\COMMIT-SCHEDULE.md` |
| Index of patches (title, body, date, expected tree) | `C:\Users\LENOVO\lodestone-patches\states.json` |
| Exact commands per patch | `C:\Users\LENOVO\lodestone-patches\PLAN.md` |
| Helper that applies the next patch and runs the tests | `C:\Users\LENOVO\lodestone-patches\apply-next.ps1` |
| Validation results for every patch | `C:\Users\LENOVO\lodestone-patches\validation\REPORT.md` |
| The repository you commit in | `C:\Users\LENOVO\lodestone-repo` |
| Finished reference project (read only, not a repo to commit in) | `C:\Users\LENOVO\lodestone` |

If `C:\Users\LENOVO\lodestone-repo` does not exist yet, follow "One-time setup" in PLAN.md. The owner
sets the GitHub remote and the git identity (`user.name`, `user.email`). Never set or change them
yourself. If they are missing, stop and ask the owner.

## Each commit date (exactly one patch)

```powershell
cd C:\Users\LENOVO\lodestone-repo
powershell -ExecutionPolicy Bypass -File C:\Users\LENOVO\lodestone-patches\apply-next.ps1
```

The script finds the next patch from the number of commits already made, refuses to run if the
working tree has changes, applies the patch and runs the tests for what changed. It never
commits. When it prints "Applied.", run the three commands it prints, exactly as printed:

```powershell
git add -A
git commit -m '<title>' -m '<body>'
git push            # the very first push is: git push -u origin main
```

Then stop until the next date.

## Rules

1. **No attribution of any kind.** Commit messages are exactly the title and body from the patch,
   nothing added: no `Co-Authored-By` lines, no "Generated with", no tool, agent or AI names, no
   emoji. The author is the owner's configured git identity only.
2. **Never change a patch, the code, the tests or the commit message.** They were validated as
   they are. Do not fix, reformat, upgrade or "improve" anything.
3. **If anything fails** (git apply or tests), commit nothing. Leave the repository as it is or
   restore it with `git checkout -- . ; git clean -fd`, and report the error output to the owner.
4. **Order matters.** Strictly in number order: no skipping, no two patches in one commit.
5. **History is append-only.** Never `--amend`, rebase, reset pushed commits, squash or
   `git push --force`.
6. Commit only what the patch adds (`target`, `.venv`, `data` and `datasets` are git-ignored).
7. Commit dates: the schedule gives dates without a year. Use the dates and year the owner tells
   you; if they did not tell you, commit on the day you work and ask.

## Checking your work

- `git rev-list --count HEAD` is the number of patches done; the next patch is that plus one.
- `git log -1 --format=%B` must match the patch's title and body in `states.json`, nothing extra.
- After the last patch (0040), the repository matches `C:\Users\LENOVO\lodestone` file for file.
