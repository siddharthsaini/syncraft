# Project skills

The project installs seven external agent skills for Syncraft development, plus one project-authored
skill. They are project-scoped, not global. The canonical copy lives in `.agents/skills/`;
`skills-lock.json` pins each external source and commit (the project-authored skill has no upstream
source, so it is not locked). Claude Code links the same skills from `.claude/skills/`.

| Skill | Source | Use for |
|---|---|---|
| `rust-best-practices` | `apollographql/skills` | Ownership, errors, linting, perf, docs |
| `rust-engineer` | `Jeffallan/claude-skills` | Rust architecture, traits, async, review |
| `rust-patterns` | `affaan-m/ecc` | Idiomatic state, errors, concurrency, modules |
| `rust-testing` | `affaan-m/ecc` | Rust test strategy and async/property testing |
| `gpui-kit` | `longbridge/gpui-kit` | GPUI composition, state ownership, events, async, testing |
| `gpui-kit-design-guides` | `longbridge/gpui-kit` | Visual hierarchy, spacing, states, accessibility, copy |
| `github-issues` | `github/awesome-copilot` | Creating and maintaining GitHub issues |
| `create-readme` | project-authored (`.agents/skills/create-readme`) | Rewriting the README: structure, tone, GFM, admonitions |

## Restore / update

```sh
npx skills install          # restore from skills-lock.json
npx skills list             # show installed skills and sources
npx skills update           # update pinned sources
```

Run `npx skills use <repo> --skill <name>` to load a skill without installing it.

## Precedence

Skills are guidance. The repository's `AGENTS.md`, the task instructions, and the actual source
code remain authoritative. In particular:

- `AGENTS.md` says not to write unit tests after writing code and to prefer end-to-end tests; that
  overrides generic test-first advice when it conflicts.
- Syncraft uses **GPUI Fast** (`gpui-fast`), not the `gpui-kit` component crate. Use the GPUI Kit
  guides for architecture and design judgment, but do not introduce `gpui-kit` components or APIs
  without an explicit migration task.
- `github-issues` describes destructive repository writes through `gh api`. Confirm the repository,
  issue, and requested change before running one.

## Security

The installer's Snyk audit reports **medium-risk** findings for `gpui-kit` and `github-issues`.
The SKILL.md and references were reviewed when installed; neither contains an executable payload.
They still run with full agent permissions, so review their instructions before use and keep them
updated from the pinned sources.

`npx` is only a development tool here. Do not commit `.npm-cache/` or generated per-agent
duplicate trees; `.agents/skills/`, `.claude/skills/`, and `skills-lock.json` are the source of truth.
