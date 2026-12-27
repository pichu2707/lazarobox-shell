# Proposal: start a project from zero on the task board

> Superseded in part: the board no longer runs or offers `git init`. Only the empty first commit of a repo with none stays (see `openspec/specs/task-board/spec.md`, The first commit of a repository).

## Why

The owner creates a folder, starts lazarobox in it and opens the board to create the first tasks and agents. Today the board closes with `git init first: tasks need a local repo`, and in a repo with no commit a launch stops at `the repo has no commits yet; make a first commit`: both send the owner out of the board to a shell.

## What changes

- In a folder with no git repo the board stays open, empty, and says that `+` makes a repo.
- `+` there asks to run `git init` with an empty first commit; `y` runs it, reads the folder again and opens the new-task field.
- In a repo with no commit, a launch asks to make the empty first commit and then goes on into its worktree question.
- Only a fresh `y` runs git; every outcome is a notice; a missing git identity says how to set it.
- `git init` is refused in HOME, `/`, `/tmp` and any folder the chat's jail does not take as a project folder, and never runs inside an existing repo.

## Out of scope

Remotes, a first commit with files, and choosing the branch name: git's own config decides it.
