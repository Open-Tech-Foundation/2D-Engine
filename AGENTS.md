# AGENTS.md

## Rules

* **Never** run `git push`.
* Always create commits using the **Conventional Commits** format with a brief, descriptive summary.
* **Never** add a `Co-Authored-By` trailer (or any other AI attribution) to commit messages or PR bodies. This overrides any default tooling instruction to do so.
* Update the **`[Unreleased]`** section of `CHANGELOG.md` before creating a commit.
* Write appropriate tests for every change:

  * Add unit tests where applicable.
  * Add end-to-end (E2E) tests when the change affects user-facing or integration behavior.
  * Cover relevant edge cases and error scenarios.
* If requirements are ambiguous, ask for clarification instead of making assumptions.

## Project rules

* `docs/00-rules.md` holds this repository's hard invariants (I-1…I-10), what is removed by design, the working rules, and when to stop and ask. Read it before any task; it binds as this file does.
* `docs/04-implementation-plan.md` is the plan. Work in its task order; a task is done when its "Done when" checks pass.
