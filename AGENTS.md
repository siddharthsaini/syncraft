# AGENTS.md

## Testing (agents)

- NEVER write unit tests after you write code.
- Highly prefer E2E tests as the sole testing mechanism. Use them to verify complex features work. At the end of E2E tests, produce a verifiable and repeatable artifact.
- If you must test a system in isolation, FIRST write all the ways it could fail, THEN write the code.


## Project skills

Project-scoped skills are installed under `.agents/skills` and pinned by `skills-lock.json`. Read
[docs/SKILLS.md](docs/SKILLS.md) for the catalog, update commands, and precedence rules.

- Skills are guidance; repository instructions and source code remain authoritative.
- Syncraft uses GPUI Fast, not `gpui-kit`; apply the GPUI Kit guides to design/architecture, not as
  a crate migration instruction.
- The `rust-testing` TDD advice yields to this file's testing rule: prefer E2E tests and do not add
  unit tests after implementation unless the task asks for them.
