# UI reference

Syncraft's GPUI shell follows the **Night** design language documented in
Horizon Offline Launcher's `docs/design-system.md`:

- a dark-to-sunset sky drawn in flat bands, with a stepped sun and a giant
  faint wordmark;
- Bricolage Grotesque for interface and display type, Geist Mono for paths,
  counts and indices;
- one violet accent, squircle plates and controls (8/12/16 px radii),
  1 px rules, index-list rows, and plates only where text needs them;
- a full-height sidebar plate and a top bar with only a bottom rule; the
logo comes from the squircle icon set in `crates/syncraft-app/logo/`.

The original launcher design is an external reference:

```text
the original launcher repository
```

It is pinned at `280c0ed` from
<https://github.com/the original launcher repository>. `reference/` is in
`.gitignore`; it is read-only design reference material and is not part of the
Syncraft build.

The bundled Bricolage Grotesque and Geist Mono files are SIL Open Font License
1.1; the licence texts live beside the fonts in
`crates/syncraft-app/fonts/`.
